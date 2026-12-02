use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    ButtonAppearance, Document, Intent, Layer, MAX_DOCUMENT_BYTES, MAX_NODES, Node, SCHEMA_VERSION,
    TextStyle, Widget, WidgetId, document::Index,
};

pub const WIDGET_BRANCH_CLIPBOARD_PREFIX: &str = "zeph3d:widget-branch:1\n";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WidgetBranch {
    pub(crate) root: WidgetId,
    pub(crate) nodes: Vec<Node>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    text_styles: BTreeMap<String, TextStyle>,
    #[serde(
        default,
        deserialize_with = "crate::button_appearance::deserialize_appearances",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    button_appearances: BTreeMap<String, ButtonAppearance>,
}

impl WidgetBranch {
    pub fn members(&self) -> impl Iterator<Item = WidgetId> + '_ {
        self.nodes.iter().map(|node| node.id)
    }

    pub fn member_count(&self) -> usize {
        self.nodes.len()
    }

    pub fn capture(document: &Document, root: WidgetId) -> Result<Self> {
        let index = Index::build(document)?;
        let root_index = *index
            .ids
            .get(&root)
            .context("The source widget no longer exists")?;
        let mut pending = vec![root_index];
        let mut members = BTreeSet::new();
        while let Some(member) = pending.pop() {
            members.insert(member);
            pending.extend(&index.children[member]);
        }
        let mut nodes: Vec<_> = members
            .into_iter()
            .map(|index| document.nodes[index].clone())
            .collect();
        let ids: BTreeSet<_> = nodes.iter().map(|node| node.id).collect();
        let mut text_styles = BTreeMap::new();
        let mut button_appearances = BTreeMap::new();
        for node in &mut nodes {
            if node.id == root {
                node.parent = None;
            }
            node.layer = None;
            map_navigation(node, |target| ids.contains(&target).then_some(target));
            if let Some(name) = node.text_style.as_deref() {
                text_styles.insert(name.to_owned(), document.text_styles[name].clone());
            }
            if let Some(name) = node.button_appearance.as_deref() {
                button_appearances
                    .insert(name.to_owned(), document.button_appearances[name].clone());
            }
        }
        Ok(Self {
            root,
            nodes,
            text_styles,
            button_appearances,
        })
    }

    pub fn insertion_root(document: &Document) -> Result<WidgetId> {
        available_ids(document)
            .next()
            .context("No free UI widget ID")
    }

    pub fn insert(
        self,
        document: &mut Document,
        page: Layer,
        parent: Option<WidgetId>,
    ) -> Result<WidgetId> {
        self.validate_structure()?;
        ensure!(
            document.has_layer(page),
            "Unknown UI page {}",
            page.as_str()
        );
        if let Some(parent) = parent {
            let index = Index::build(document)?;
            let position = *index
                .ids
                .get(&parent)
                .context("The destination widget no longer exists")?;
            ensure!(
                index.layers[position] == page,
                "The destination widget is on another page"
            );
            ensure!(
                document.nodes[position].kind.is_container(),
                "The destination widget cannot contain children"
            );
        }
        ensure!(
            document.nodes.len() + self.nodes.len() <= MAX_NODES,
            "The pasted branch would exceed the UI widget limit"
        );
        let mut free = available_ids(document);
        let root = free.next().context("No free UI widget ID")?;
        let mut ids = BTreeMap::from([(self.root, root)]);
        for node in self.nodes.iter().filter(|node| node.id != self.root) {
            ids.insert(node.id, free.next().context("No free UI widget ID")?);
        }
        let mut draft = document.clone();
        self.populate(&mut draft, page, parent, &ids)?;
        draft.validate()?;
        *document = draft;
        Ok(root)
    }

    pub(crate) fn populate(
        self,
        draft: &mut Document,
        page: Layer,
        parent: Option<WidgetId>,
        ids: &BTreeMap<WidgetId, WidgetId>,
    ) -> Result<()> {
        let root = ids[&self.root];
        for mut node in self.nodes {
            if let Some(name) = node.text_style.as_deref() {
                let style = &self.text_styles[name];
                if draft.text_styles.get(name) != Some(style) {
                    node.unlink_text_style(style.clone());
                }
            }
            if let Some(name) = node.button_appearance.as_deref() {
                let appearance = &self.button_appearances[name];
                if draft.button_appearances.get(name) != Some(appearance) {
                    node.button_appearance = None;
                    node.button_fills = Some(Box::new(appearance.fills));
                }
            }
            node.id = ids[&node.id];
            node.parent = if node.id == root {
                parent
            } else {
                node.parent.map(|source| ids[&source])
            };
            node.layer = node.parent.is_none().then_some(page);
            map_navigation(&mut node, |target| ids.get(&target).copied());
            match node.kind {
                Widget::Button {
                    intent: Intent::OpenPage { page: target },
                } => {
                    ensure!(
                        draft.has_layer(target),
                        "The pasted button opens missing UI page {}",
                        target.as_str()
                    );
                    draft.schema_version = SCHEMA_VERSION;
                }
                Widget::Button {
                    intent: Intent::Back | Intent::ActionList { .. },
                } => draft.schema_version = SCHEMA_VERSION,
                Widget::Button {
                    intent: Intent::HostAction { .. },
                } => {
                    draft.schema_version = draft.schema_version.max(2);
                }
                _ => {}
            }
            draft.nodes.push(node);
        }
        Ok(())
    }

    pub(crate) fn validate_structure(&self) -> Result<()> {
        ensure!(
            (1..=MAX_NODES).contains(&self.nodes.len()),
            "Invalid UI branch size"
        );
        let parents: BTreeMap<_, _> = self
            .nodes
            .iter()
            .map(|node| (node.id, node.parent))
            .collect();
        ensure!(
            parents.len() == self.nodes.len() && !parents.contains_key(&0),
            "Duplicate or invalid UI branch widget ID"
        );
        ensure!(
            parents.get(&self.root) == Some(&None),
            "The UI branch has no valid root"
        );
        for node in &self.nodes {
            let mut ancestor = node.id;
            for _ in 0..parents.len() {
                if ancestor == self.root {
                    break;
                }
                ancestor = parents
                    .get(&ancestor)
                    .copied()
                    .flatten()
                    .context("The UI branch contains an orphan")?;
            }
            ensure!(ancestor == self.root, "The UI branch contains a cycle");
            ensure!(
                node.layer.is_none(),
                "UI branch widgets cannot declare a page"
            );
            ensure!(
                node.text_style
                    .as_deref()
                    .is_none_or(|name| self.text_styles.contains_key(name)),
                "Missing UI branch text style"
            );
            ensure!(
                node.button_appearance
                    .as_deref()
                    .is_none_or(|name| self.button_appearances.contains_key(name)
                        && node.button_fills.is_none()),
                "Missing or conflicting UI branch button appearance"
            );
            ensure!(
                [
                    node.navigation.up,
                    node.navigation.down,
                    node.navigation.left,
                    node.navigation.right
                ]
                .into_iter()
                .flatten()
                .all(|target| parents.contains_key(&target)),
                "UI branch navigation points outside the branch"
            );
        }
        Ok(())
    }

    pub fn to_text(&self) -> Result<String> {
        let payload = serde_json::to_string(self)?;
        ensure!(
            payload.len() <= MAX_DOCUMENT_BYTES,
            "The UI branch is too large for the clipboard"
        );
        Ok(format!("{WIDGET_BRANCH_CLIPBOARD_PREFIX}{payload}"))
    }

    pub fn from_text(text: &str) -> Result<Self> {
        let payload = text
            .strip_prefix(WIDGET_BRANCH_CLIPBOARD_PREFIX)
            .context("The clipboard does not contain a Zeph3D widget branch")?;
        ensure!(
            payload.len() <= MAX_DOCUMENT_BYTES,
            "The UI branch is too large for the clipboard"
        );
        let branch: Self =
            serde_json::from_str(payload).context("Invalid UI branch clipboard data")?;
        branch.validate_structure()?;
        Ok(branch)
    }
}

pub(crate) fn available_ids(document: &Document) -> impl Iterator<Item = WidgetId> + use<> {
    let used: BTreeSet<_> = document.nodes.iter().map(|node| node.id).collect();
    (1..=WidgetId::MAX).filter(move |id| !used.contains(id))
}

fn map_navigation(node: &mut Node, map: impl Fn(WidgetId) -> Option<WidgetId>) {
    let crate::Navigation {
        up,
        down,
        left,
        right,
    } = &mut node.navigation;
    for target in [up, down, left, right] {
        *target = target.and_then(&map);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &[u8] = br#"{
        "schema_version":3,
        "layers":[{"layer":"source"},{"layer":"details"}],
        "text_styles":{"title":{"font_size":24}},
        "nodes":[
            {"id":8,"parent":900,"kind":{"type":"button","intent":"back"},"text":"First",
             "text_style":"title","navigation":{"down":77,"up":10}},
            {"id":900,"layer":"source","kind":{"type":"panel"},"layout":{"flow":"column"}},
            {"id":77,"parent":900,"kind":{"type":"button","intent":{"open_page":{"page":"details"}}},
             "text":"Second","navigation":{"up":8}},
            {"id":10,"layer":"source","kind":{"type":"button","intent":"back"},"text":"Outside"}
        ]
    }"#;

    #[test]
    fn widget_branch_remaps_references_and_preserves_the_source_style() -> Result<()> {
        let source = Document::from_json(SOURCE)?;
        let branch = WidgetBranch::capture(&source, 900)?;
        let payload = branch.to_text()?;
        let mut destination = Document::from_json(br#"{
            "schema_version":3,
            "layers":[{"layer":"details"}],
            "text_styles":{"title":{"font_size":52}},
            "nodes":[{"id":1,"kind":{"type":"panel"}},{"id":2,"kind":{"type":"label"},"text":"Existing"}]
        }"#)?;
        let root =
            WidgetBranch::from_text(&payload)?.insert(&mut destination, Layer::Hud, Some(1))?;
        assert_eq!(root, 3);
        let [first, copied_root, second] = &destination.nodes[2..] else {
            panic!("wrong branch members");
        };
        assert_eq!((first.id, copied_root.id, second.id), (4, 3, 5));
        assert_eq!(
            (first.parent, copied_root.parent, second.parent),
            (Some(3), Some(1), Some(3))
        );
        assert_eq!(
            (
                first.navigation.up,
                first.navigation.down,
                second.navigation.up
            ),
            (None, Some(5), Some(4))
        );
        assert_eq!(
            (first.text_style.as_deref(), first.font_size),
            (None, Some(24.0))
        );
        assert_eq!(destination.text_styles["title"].font_size, Some(52.0));
        Ok(())
    }

    #[test]
    fn widget_branch_rejects_missing_dependencies_and_forged_root_without_edits() -> Result<()> {
        let source = Document::from_json(SOURCE)?;
        let branch = WidgetBranch::capture(&source, 900)?;
        let mut destination = Document::from_json(br#"{"schema_version":3,"nodes":[]}"#)?;
        let before = destination.clone();
        let error = branch
            .clone()
            .insert(&mut destination, Layer::Hud, None)
            .unwrap_err();
        assert!(error.to_string().contains("details"));
        assert_eq!(destination, before);

        let mut malformed = branch;
        malformed.nodes[0].parent = Some(malformed.nodes[0].id);
        assert!(WidgetBranch::from_text(&malformed.to_text()?).is_err());
        assert!(
            malformed
                .insert(&mut destination, Layer::Hud, None)
                .is_err()
        );
        assert_eq!(destination, before);
        Ok(())
    }
}

use anyhow::{Context, Result, bail, ensure};
use zeph_render::editing::{EditCommand, EntityAxis, EntityPropertyEdit, EntityTransformField};

use crate::editor::{Editor, viewport::TransformOperation};

use super::split_argument;

pub(super) const PROPERTY_ACTION: &str = "set_entity_property";

pub(super) fn transform<'a>(
    name: &str,
    args: &'a str,
) -> Result<(Option<&'a str>, TransformOperation)> {
    let (target, args) = if let Some(args) = args.strip_prefix('@') {
        let (entity, values) = split_argument(args);
        ensure!(!entity.is_empty(), "Put the entity ID directly after @");
        (Some(entity), values)
    } else {
        (None, args)
    };
    let mut words = args.split_whitespace();
    let operation = match name {
        "move" => TransformOperation::Translate {
            delta: vector(&mut words)?,
        },
        "rotate" => {
            let axis = axis(words.next().context("Use rotate <x|y|z> <degrees>.")?)?;
            let degrees = next_number(&mut words)?;
            TransformOperation::Rotate {
                axis: axis.index(),
                degrees,
            }
        }
        "scale" => {
            let x = next_number(&mut words)?;
            let factors = if let Some(y) = words.next() {
                [x, number(y)?, next_number(&mut words)?]
            } else {
                [x; 3]
            };
            TransformOperation::Scale { factors }
        }
        _ => bail!("Unknown transform command"),
    };
    ensure!(
        words.next().is_none(),
        "Unexpected extra transform argument"
    );
    Ok((target, operation))
}

fn vector(words: &mut std::str::SplitWhitespace<'_>) -> Result<[f32; 3]> {
    Ok([
        next_number(words)?,
        next_number(words)?,
        next_number(words)?,
    ])
}

fn next_number(words: &mut std::str::SplitWhitespace<'_>) -> Result<f32> {
    number(
        words
            .next()
            .context("Missing transform number. Type help for syntax.")?,
    )
}

fn number(input: &str) -> Result<f32> {
    let value: f32 = input
        .parse()
        .with_context(|| format!("Expected a number, got {input:?}"))?;
    ensure!(value.is_finite(), "Expected a finite number");
    Ok(value)
}

fn axis(input: &str) -> Result<EntityAxis> {
    EntityAxis::ALL
        .into_iter()
        .find(|axis| axis.label().eq_ignore_ascii_case(input))
        .context("Choose axis X, Y, or Z")
}

pub(super) fn set(editor: &mut Editor, args: &str) -> Result<()> {
    let (field, value) = split_argument(args);
    ensure!(!value.is_empty(), "Use set <property> <value>.");
    let property = match field {
        "name" => EntityPropertyEdit::Name {
            value: if value.starts_with('"') {
                serde_json::from_str(value).context("Expected a quoted name")?
            } else {
                value.to_owned()
            },
        },
        "visual" => EntityPropertyEdit::Visual {
            value: serde_json::from_str(value).context("Expected a visual JSON object or null")?,
        },
        _ => {
            let (group, field) = field
                .rsplit_once('.')
                .context("Choose name, visual, a transform axis, or <component-id>.<field>")?;
            let transform = match group {
                "translation" | "position" => Some(EntityTransformField::Translation),
                "rotation_degrees" | "rotation" => Some(EntityTransformField::RotationDegrees),
                "scale" => Some(EntityTransformField::Scale),
                _ => None,
            };
            if let Some(property) = transform {
                EntityPropertyEdit::Transform {
                    property,
                    axis: axis(field)?,
                    value: number(value)?,
                }
            } else {
                ensure!(
                    group.contains('/') && !field.is_empty(),
                    "Expected <component-id>.<field>"
                );
                EntityPropertyEdit::Component {
                    component: group.to_owned(),
                    property: field.to_owned(),
                    value: serde_json::from_str(value).context("Expected a JSON value or null")?,
                }
            }
        }
    };
    let entities: Vec<_> = editor.entities.selected_ids().map(str::to_owned).collect();
    ensure!(!entities.is_empty(), "Select an entity first");
    editor.invoke_action(
        PROPERTY_ACTION,
        Some(EditCommand::SetEntityProperty {
            scene: editor.selected.clone(),
            entities,
            property,
        }),
    )
}

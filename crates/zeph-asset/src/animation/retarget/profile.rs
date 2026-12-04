use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

use super::{RetargetJointMapping, RetargetTranslation};
use crate::{
    ContentHash,
    animation::{MAX_JOINTS, SkinAsset},
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetargetProfile {
    pub version: u32,
    pub donor_rig: String,
    pub target_rig: String,
    pub joints: Vec<RetargetJointMapping>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translation: Option<RetargetTranslation>,
    #[serde(default)]
    pub alignment_yaw_degrees: f32,
}

impl RetargetProfile {
    pub const VERSION: u32 = 1;

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.version == Self::VERSION,
            "Unsupported retarget profile version {}",
            self.version
        );
        ensure!(
            is_rig_signature(&self.donor_rig) && is_rig_signature(&self.target_rig),
            "Retarget profile rig signatures must be 64 lowercase hexadecimal digits"
        );
        ensure!(
            (1..=MAX_JOINTS).contains(&self.joints.len()),
            "Retarget profile requires 1 to {MAX_JOINTS} joint mappings"
        );
        ensure!(
            self.alignment_yaw_degrees.is_finite(),
            "Retarget alignment yaw must be finite"
        );

        let mut sources = BTreeMap::new();
        let mut targets = BTreeSet::new();
        for mapping in &self.joints {
            let source = mapping.source.as_str();
            let target = mapping.target.as_str();
            ensure!(
                valid_joint_name(source) && valid_joint_name(target),
                "Retarget profile joint mappings require valid names"
            );
            ensure!(
                sources.insert(source, target).is_none(),
                "Donor joint {source:?} is mapped more than once"
            );
            ensure!(
                targets.insert(target),
                "Target joint {target:?} is mapped more than once"
            );
        }
        if let Some(settings) = &self.translation {
            ensure!(
                sources.get(settings.source.as_str()).copied() == Some(settings.target.as_str()),
                "Retarget profile translation must use a mapped donor and target joint pair"
            );
            ensure!(
                settings.scale.is_finite() && settings.scale > 0.0,
                "Retarget translation scale must be finite and positive"
            );
        }
        Ok(())
    }
}

impl SkinAsset {
    /// Fingerprints the joint forest, rest transforms and inverse binds independently of joint order.
    pub fn retarget_rig_signature(&self) -> String {
        let roots = self.joints.len();
        let mut children = vec![Vec::new(); roots + 1];
        // Parents always precede their children in a validated skin.
        for (index, joint) in self.joints.iter().enumerate().rev() {
            let mut hasher = blake3::Hasher::new_derive_key("Zeph3D v1 retarget rig joint");
            let name = self.joint_name(index).unwrap_or_default();
            hasher.update(&[name.len() as u8]);
            hasher.update(name.as_bytes());
            let rest = joint.rest;
            for value in rest
                .translation
                .into_iter()
                .chain(rest.rotation)
                .chain(rest.scale)
            {
                hasher.update(&value.to_le_bytes());
            }
            for value in self.inverse_bind[index].to_cols_array() {
                hasher.update(&value.to_le_bytes());
            }
            hash_children(&mut hasher, &mut children[index]);
            let parent = joint.parent.map_or(roots, usize::from);
            children[parent].push(*hasher.finalize().as_bytes());
        }
        let mut hasher = blake3::Hasher::new_derive_key("Zeph3D v1 retarget rig roots");
        hash_children(&mut hasher, &mut children[roots]);
        hasher.finalize().to_hex().to_string()
    }
}

fn hash_children(hasher: &mut blake3::Hasher, children: &mut [ContentHash]) {
    children.sort_unstable();
    for child in children {
        hasher.update(child);
    }
}

fn is_rig_signature(signature: &str) -> bool {
    signature.len() == 64
        && signature
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn valid_joint_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.len() <= SkinAsset::MAX_JOINT_NAME_BYTES
        && !name.chars().any(char::is_control)
}

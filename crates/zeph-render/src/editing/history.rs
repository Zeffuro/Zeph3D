use super::{EditCommand, EntityPropertyEdit, EntityTransformField, RuntimeUiEdit};

impl EditCommand {
    pub(super) fn history_label(&self) -> &'static str {
        match self {
            Self::SetAnimationGraph { .. } => "Edit animation graph asset",
            Self::ShareAnimationStateMachine { .. } => "Share animation state machine",
            Self::SetBehaviorGraph { .. } => "Edit gameplay graph asset",
            Self::MigrateBehaviorGraph { .. } => "Migrate gameplay graph bindings",
            Self::ShareBehaviorGraph { .. } => "Share gameplay state machine",
            Self::CreateRuntimeUi { .. } => "Create Runtime UI",
            Self::MakeFinishMarker { .. } => "Make Finish Marker",
            Self::AddGoalTrigger { .. } => "Add goal trigger",
            Self::LinkRuntimeUi { .. } => "Link Runtime UI",
            Self::SetDefaultRuntimeUi { .. } => "Change default Runtime UI",
            Self::SetSceneRuntimeUiMode { .. } => "Change scene Runtime UI mode",
            Self::SetRuntimeUiStartupPage { .. } => "Change scene UI startup page",
            Self::EditRuntimeUi { operation, .. } => operation.history_label(),
            Self::SetGameplayValue { .. } => "Change scene gameplay value",
            Self::SetGameVariable { .. } => "Change game variable",
            Self::SetScriptVisualPointerEvents { .. } => "Change script pointer events",
            Self::SetWorldSelection { .. } => "Change World Selection",
            Self::SetGameplayUiAction { .. } => "Change gameplay UI action",
            Self::SetHudGameplayLabel { .. } => "Change HUD gameplay label",
            Self::SetWidgetGameplayVisibility { .. } => "Change gameplay widget visibility",
            Self::SetScriptWidget { .. } => "Change widget script name",
            Self::SetInputMap { .. } => "Change input actions",
            Self::SetProjectTitle { .. } => "Rename project",
            Self::SetProjectBranding { .. } => "Change project branding",
            Self::SetGameplayCatalog { .. } => "Change gameplay catalog",
            Self::SetGameplaySaves { .. } => "Change gameplay saves",
            Self::SetProjectSettings { .. } => "Change project settings",
            Self::SetCollisionLayers { .. } => "Change collision layers",
            Self::SetNvidiaSettings { .. } => "Change NVIDIA settings",
            Self::SetDefaultScene { .. } => "Change default scene",
            Self::CreateScene { .. } | Self::CreateScene2d { .. } => "Create scene",
            Self::ConvertDemoGeometry { .. } => "Convert demo geometry",
            Self::CreateSkinnedScene { .. } => "Create animation scene",
            Self::SetAnimationPlayback { .. } => "Change animation playback",
            Self::SetAnimationMarkers { .. } => "Change animation markers",
            Self::SetSceneTitle { .. } => "Rename scene",
            Self::SetSceneFolder { .. } => "Change scene folder",
            Self::SetSceneCameras { .. } => "Change scene cameras",
            Self::SetSceneBackground { .. } => "Change scene background",
            Self::SetSceneProjection { .. } => "Change scene projection",
            Self::SetPhysicsHinges { .. } => "Change physics hinges",
            Self::SetPhysicsConstraints { .. } => "Change physics constraints",
            Self::SetPhysicsCollider { .. } => "Change physics collider",
            Self::SetColliderFilter { .. } => "Change collider filter",
            Self::SetSceneAlphaToCoverage { .. } => "Change alpha-to-coverage",
            Self::SetMaterialAnisotropy { .. } => "Change material anisotropy",
            Self::SetVisibilityMaterials { .. } => "Change visibility materials",
            Self::SetVisibilityTransparency { .. } => "Change visibility transparency",
            Self::SetHybridSprite { .. } => "Edit world sprite",
            Self::SetEntityHdr { .. } => "Change scene HDR",
            Self::SetLocalLights { .. } => "Change local lights",
            Self::SetFog { .. } => "Change distance fog",
            Self::SetHeightFog { .. } => "Change height fog",
            Self::SetShadowCascades { .. } => "Change shadow cascades",
            Self::SetBloom { .. } => "Change bloom",
            Self::SetScreenEdges { .. } => "Change screen edges",
            Self::SetGrade { .. } => "Change color grading",
            Self::SetAmbientOcclusion { .. } => "Change ambient occlusion",
            Self::SetCharacter { .. } => "Change character settings",
            Self::SetSensorConnections2d { .. } => "Change 2D sensor connections",
            Self::SetNavigation { .. } => "Change navigation settings",
            Self::BakeNavigation { .. } => "Bake navigation",
            Self::SetDuel { .. } => "Change duel settings",
            Self::CreateEntity { .. } => "Create entity",
            Self::PlaceMeshOnGround { .. } => "Place mesh on ground",
            Self::DuplicateEntities { .. } => "Duplicate entities",
            Self::PasteEntities { .. } => "Paste entities",
            Self::DeleteEntity { .. } => "Delete entity",
            Self::RenameEntity { .. } => "Rename entity",
            Self::SetEntityEditorState { .. } => "Change entity visibility or lock",
            Self::SetEntityTransform { .. } => "Transform entities",
            Self::SetParticleEmitter { .. } => "Change particle emitter",
            Self::SetTerrain { .. } => "Edit terrain",
            Self::SculptTerrain { .. } => "Sculpt terrain",
            Self::ReparentEntity { .. } => "Reparent entity",
            Self::SetEntityVisual { .. } => "Change entity visual",
            Self::SetEntityProperty { property, .. } => property.history_label(),
            Self::CapturePrefab { .. } => "Capture prefab",
            Self::DefinePrefab { .. } => "Define prefab",
            Self::InstantiatePrefab { .. } => "Instantiate prefab",
            Self::RevertPrefabOverrides { .. } => "Revert prefab overrides",
            Self::ApplyPrefabOverrides { .. } => "Apply prefab overrides",
            Self::DetachPrefab { .. } => "Detach prefab",
            Self::DefineRecipe { .. } => "Define recipe",
            Self::InstallRecipePackage { .. } | Self::InstallRecipePackages { .. } => {
                "Install recipe package"
            }
            Self::ApplyRecipe { .. } => "Apply recipe",
            Self::RefreshRecipe { .. } => "Refresh recipe",
            Self::Undo {} => "Undo",
            Self::Redo {} => "Redo",
        }
    }
}

impl EntityPropertyEdit {
    fn history_label(&self) -> &'static str {
        match self {
            Self::RevertPrefab { .. } => "Revert prefab properties",
            Self::Name { .. } => "Rename entity",
            Self::Transform { property, .. } => match property {
                EntityTransformField::Translation => "Move entities",
                EntityTransformField::RotationDegrees => "Rotate entities",
                EntityTransformField::Scale => "Scale entities",
            },
            Self::TransformFields { .. } => "Edit entity transforms",
            Self::Visual { .. } | Self::VisualFields { .. } => "Change entity visual",
            Self::AnimationStateMachine { .. } => "Edit animation state machine",
            Self::ReplaceLocomotionWithAnimationStateMachine { .. } => {
                "Replace locomotion with animation state machine"
            }
            Self::AnimationGraphBinding { .. } => "Bind animation graph",
            Self::BehaviorStateMachine { .. } => "Edit gameplay state machine",
            Self::BehaviorGraphBinding { .. } => "Bind gameplay graph",
            Self::SpriteAnimation { .. } => "Edit sprite animation",
            Self::ProjectShader { .. } => "Edit surface shader",
            Self::BoxTrigger3d { .. } => "Edit 3D trigger",
            Self::BoneTrigger3d { .. } => "Edit Bone Trigger 3D",
            Self::ComponentPresence { present: true, .. } => "Add component",
            Self::ComponentPresence { present: false, .. } => "Remove component",
            Self::Component { .. } | Self::ComponentFields { .. } => "Edit component properties",
        }
    }
}

impl RuntimeUiEdit {
    fn history_label(&self) -> &'static str {
        match self {
            Self::SetWidget { .. } => "Edit UI widget",
            Self::SetText { .. } => "Edit UI text",
            Self::CreateTextStyle { .. } => "Create UI text style",
            Self::SetTextStyle { .. } => "Edit UI text style",
            Self::DeleteTextStyle { .. } => "Delete UI text style",
            Self::CreateButtonAppearance { .. } => "Create UI button appearance",
            Self::SetButtonFills { .. } => "Edit UI button appearance",
            Self::SetButtonSounds { .. } => "Edit UI button sounds",
            Self::SetLayout { .. } => "Change UI widget layout",
            Self::SetState { .. } => "Change UI widget state",
            Self::SetNavigation { .. } => "Change UI widget navigation",
            Self::Reparent { .. } => "Reparent UI widget",
            Self::ReorderWidget { .. } => "Reorder UI widget",
            Self::SetLayerFocus { .. } => "Change UI page focus",
            Self::SetStartupLayer { .. } => "Change UI startup page",
            Self::SetReferenceResolution { .. } => "Change UI reference resolution",
            Self::AddPage { .. } => "Add UI page",
            Self::DuplicatePage { .. } => "Duplicate UI page",
            Self::DeletePage { .. } => "Delete UI page",
            Self::SetPagePolicy { .. } => "Change UI page policy",
            Self::AddWidget { .. } => "Add UI widget",
            Self::DuplicateWidgetBranch { .. } => "Duplicate UI widget",
            Self::PasteWidgetBranch { .. } => "Paste UI widget",
            Self::DefineComponent { .. } => "Define UI component",
            Self::InsertComponent { .. } => "Insert UI component",
            Self::ResetComponentWidget { .. } => "Reset UI component overrides",
            Self::MakeComponentIndependent { .. } => "Detach UI component",
            Self::RemoveComponentSource { .. } => "Remove UI component source",
            Self::DeleteWidget { .. } => "Delete UI widget",
        }
    }
}

#[cfg(test)]
mod tests {
    use anyhow::Result;

    use super::super::{EditCommand, EditSession};

    #[test]
    fn labels_remain_in_stack_order_through_undo_redo_and_cancel() -> Result<()> {
        let mut session = EditSession::read_manifest(
            br#"{
                "version":1,"title":"Project","default_scene":"lab",
                "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],
                    "geometry":{"type":"physics_2d","gravity":[0,-9.8],
                        "bodies":[{"position":[0,1],"collider":{"type":"ball","radius":0.5},"color":[1,1,1]}]}}]
            }"#
            .as_slice(),
        )?;
        session.execute(EditCommand::SetProjectTitle {
            title: "Renamed project".into(),
        })?;
        session.execute(EditCommand::SetSceneTitle {
            scene: "lab".into(),
            title: "Renamed lab".into(),
        })?;
        assert!(
            session
                .undo_history()
                .eq(["Rename project", "Rename scene"])
        );

        session.execute(EditCommand::Undo {})?;
        session.execute(EditCommand::Undo {})?;
        assert_eq!(session.undo_history().len(), 0);
        assert!(
            session
                .redo_history()
                .eq(["Rename scene", "Rename project"])
        );

        session.begin_transaction()?;
        session.preview_transaction([EditCommand::SetSceneBackground {
            scene: "lab".into(),
            color: [1.0, 0.0, 0.0],
        }])?;
        assert_eq!(session.undo_history().len(), 0);
        assert_eq!(session.redo_history().next_back(), Some("Rename project"));
        session.cancel_transaction()?;
        session.execute(EditCommand::Redo {})?;
        assert_eq!(session.undo_history().next_back(), Some("Rename project"));
        assert_eq!(session.redo_history().next_back(), Some("Rename scene"));
        session.execute(EditCommand::Redo {})?;
        assert!(
            session
                .undo_history()
                .eq(["Rename project", "Rename scene"])
        );
        assert_eq!(session.redo_history().len(), 0);
        Ok(())
    }
}

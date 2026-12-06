mod bone_trigger;
mod camera_obstacle;
mod decal;
mod foliage;
mod foliage_density;
mod game;
mod luau;
mod outline;
mod physics_2d;
mod physics_3d;
mod pointer_area;
mod project_shader;
mod references;
mod trail;
mod wasm;
mod world_selectable;

use std::collections::{BTreeMap, HashSet};
use std::io::{self, Write};
use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};
use zeph_asset::AssetId;
use zeph_gameplay::properties::references::NativeField;

use crate::script_properties::{self, MAX_PROPERTIES, OVERRIDE_PREFIX, ScriptValue};

pub use bone_trigger::{BONE_TRIGGER_3D_ID, BoneTrigger3d, BoneTriggerWindow};
pub use camera_obstacle::CAMERA_OBSTACLE_ID;
pub use decal::PROJECTED_DECAL_ID;
pub(crate) use decal::ProjectedDecal;
pub(crate) use foliage::FoliageWind;
use foliage_density::FoliageDensity;
pub use game::{
    GameComponent, GameComponentRegistration, GameScriptField, RuntimeComponentSnapshot,
    register_game_components,
};
pub use luau::LUAU_SCRIPT_ID;
pub use outline::OUTLINE_ID;
pub(crate) use outline::Outline;
pub use physics_2d::{
    BOX_COLLIDER_2D_ID, CHARACTER_BODY_2D_ID, CIRCLE_COLLIDER_2D_ID, CharacterBody2d, Collider2d,
    ColliderShape2d, RIGID_BODY_2D_ID, RigidBody2d, TOP_DOWN_MOVEMENT_ID, TopDownMovement,
};
pub(crate) use physics_3d::rigid_body_parent_basis;
pub use physics_3d::{
    BOX_COLLIDER_3D_ID, BOX_TRIGGER_3D_ID, BoxTrigger3d, CHARACTER_MOTOR_3D_ID,
    CharacterMotorSettings3d, RIGID_BODY_3D_ID, RigidBody3d,
};
pub use pointer_area::POINTER_AREA_ID;
pub use project_shader::PROJECT_SHADER_ID;
pub use references::SHARED_VISUAL_ID;
pub(crate) use references::validate_entity_reference_path;
use references::{SHARED_VISUAL_DESCRIPTOR, SHARED_VISUAL_V1, SharedVisual};
pub use trail::MOVEMENT_TRAIL_ID;
pub(crate) use trail::MovementTrail;
#[cfg(any(feature = "luau", feature = "wasm"))]
pub(crate) use trail::{MAX_SCENE_SEGMENTS, MovementTrailScriptFields};
pub use wasm::WASM_SCRIPT_ID;
pub use world_selectable::WORLD_SELECTABLE_ID;
pub use zeph_physics::MotorShape3d;
pub use zeph_scene::PointerArea;

pub const VISUAL_OFFSET_ID: &str = "zeph/visual-offset";
pub const VISUAL_YAW_ID: &str = "zeph/visual-yaw";
pub const ANIMATION_STATE_MACHINE_ID: &str = zeph_gameplay::properties::ANIMATION_COMPONENT_ID;
pub const BEHAVIOR_STATE_MACHINE_ID: &str = "zeph/behavior-state-machine";
const BEHAVIOR_STATE_MACHINE_LABEL: &str = "Gameplay State Machine";
pub const SPRITE_ANIMATION_ID: &str = "zeph/sprite-animation";
const MAX_ID_BYTES: usize = 96;
pub(crate) const MAX_COMPONENTS: usize = 16;
const MAX_PAYLOAD_BYTES: usize = 16 * 1024;
const MAX_PAYLOAD_DEPTH: usize = 8;
const MAX_PAYLOAD_NODES: usize = 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ComponentValue {
    Bool(bool),
    Number(f32),
    Reference(String),
    Script(ScriptValue),
    Unset,
}

pub type ComponentFieldEdits = BTreeMap<String, Option<ComponentValue>>;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ComponentFieldKind {
    Bool,
    Number {
        min: f32,
        max: f32,
        units: &'static str,
    },
    Integer {
        min: i16,
        max: i16,
    },
    Asset {
        namespace: &'static str,
    },
    Entity,
}

#[derive(Clone, Debug, Serialize)]
pub struct ComponentField {
    pub id: &'static str,
    pub label: &'static str,
    pub kind: ComponentFieldKind,
    pub default: ComponentValue,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct ComponentDescriptor {
    pub id: &'static str,
    pub version: u32,
    pub label: &'static str,
    pub fields: &'static [ComponentField],
    #[serde(skip)]
    decode: fn(&Map<String, Value>) -> Result<DecodedComponent>,
    #[serde(skip)]
    migrate_from: Option<fn(&mut AuthoredComponent) -> bool>,
}

const fn axis(id: &'static str, label: &'static str) -> ComponentField {
    ComponentField {
        id,
        label,
        kind: ComponentFieldKind::Number {
            min: -64.0,
            max: 64.0,
            units: "scene units",
        },
        default: ComponentValue::Number(0.0),
    }
}

const VISUAL_OFFSET_FIELDS: [ComponentField; 4] = [
    ComponentField {
        id: "enabled",
        label: "Enabled",
        kind: ComponentFieldKind::Bool,
        default: ComponentValue::Bool(true),
    },
    axis("x", "X"),
    axis("y", "Y"),
    axis("z", "Z"),
];

const VISUAL_YAW_FIELD: ComponentField = ComponentField {
    id: "yaw",
    label: "Yaw",
    kind: ComponentFieldKind::Number {
        min: -180.0,
        max: 180.0,
        units: "degrees",
    },
    default: ComponentValue::Number(0.0),
};

static DESCRIPTORS: &[ComponentDescriptor] = &[
    ComponentDescriptor {
        id: VISUAL_OFFSET_ID,
        version: 1,
        label: "Visual Offset",
        fields: &VISUAL_OFFSET_FIELDS,
        decode: decode_visual_offset,
        migrate_from: None,
    },
    ComponentDescriptor {
        id: VISUAL_YAW_ID,
        version: 1,
        label: "Visual Yaw",
        fields: &[VISUAL_YAW_FIELD],
        decode: decode_visual_yaw,
        migrate_from: None,
    },
    SHARED_VISUAL_DESCRIPTOR,
    camera_obstacle::DESCRIPTOR,
    decal::DESCRIPTOR,
    outline::DESCRIPTOR,
    trail::DESCRIPTOR,
    project_shader::DESCRIPTOR,
    foliage::DESCRIPTOR,
    foliage_density::DESCRIPTOR,
    luau::DESCRIPTOR,
    wasm::DESCRIPTOR,
    physics_2d::CHARACTER_BODY,
    physics_2d::RIGID_BODY,
    physics_2d::BOX_COLLIDER,
    physics_2d::CIRCLE_COLLIDER,
    physics_2d::TOP_DOWN_MOVEMENT,
    physics_3d::CHARACTER_MOTOR,
    physics_3d::BOX_COLLIDER,
    physics_3d::BOX_TRIGGER,
    bone_trigger::DESCRIPTOR,
    physics_3d::RIGID_BODY,
    pointer_area::DESCRIPTOR,
    world_selectable::DESCRIPTOR,
    ComponentDescriptor {
        id: ANIMATION_STATE_MACHINE_ID,
        version: 1,
        label: "Animation State Machine",
        fields: &[],
        decode: decode_animation_state_machine,
        migrate_from: None,
    },
    ComponentDescriptor {
        id: BEHAVIOR_STATE_MACHINE_ID,
        version: 1,
        label: BEHAVIOR_STATE_MACHINE_LABEL,
        fields: &[],
        decode: decode_behavior_state_machine,
        migrate_from: None,
    },
    ComponentDescriptor {
        id: SPRITE_ANIMATION_ID,
        version: 1,
        label: "Sprite Animation",
        fields: &[],
        decode: decode_sprite_animation,
        migrate_from: None,
    },
];

pub fn descriptors() -> &'static [ComponentDescriptor] {
    game::current_descriptors().unwrap_or(DESCRIPTORS)
}

pub fn descriptor(id: &str) -> Option<&'static ComponentDescriptor> {
    descriptors().iter().find(|schema| schema.id == id)
}

pub fn field_description(id: &str, field: &str) -> Option<&'static str> {
    match (id, field) {
        (VISUAL_YAW_ID, "yaw") => {
            Some("Turn the model around its local Y axis. The character moves along local -Z.")
        }
        (OUTLINE_ID, "enabled") => Some("Draw a contour around the attached visual."),
        (OUTLINE_ID, "width") => {
            Some("Sprites use source texels. Meshes use hundredths of the normalized model unit.")
        }
        (OUTLINE_ID, "on_hover") => {
            Some("Show the outline while the pointer is over the visible part of this entity.")
        }
        (OUTLINE_ID, "pixelated") => Some("Use stepped edges for a Sprite outline."),
        (OUTLINE_ID, "red" | "green" | "blue") => Some("Linear color channel of the contour."),
        (MOVEMENT_TRAIL_ID, "enabled") => Some("Record and draw the entity's movement trail."),
        (MOVEMENT_TRAIL_ID, "camera_facing") => {
            Some("Face the active camera in 3D. Turn off to draw the trail in the XY plane.")
        }
        (MOVEMENT_TRAIL_ID, "lifetime_ticks") => {
            Some("Trail points expire after this many fixed ticks.")
        }
        (MOVEMENT_TRAIL_ID, "max_segments") => Some("Segments reserved for this entity's trail."),
        (MOVEMENT_TRAIL_ID, "min_distance") => {
            Some("Move at least this far before recording another trail point.")
        }
        (MOVEMENT_TRAIL_ID, "break_distance") => {
            Some("Clear the trail when the entity moves this far in one fixed update.")
        }
        (POINTER_AREA_ID, "width") => Some("Full width along the entity's local X axis."),
        (POINTER_AREA_ID, "height") => Some("Full height along the entity's local Y axis."),
        (POINTER_AREA_ID, "depth") => {
            Some("Full depth along the entity's local Z axis. Only used for a box.")
        }
        (POINTER_AREA_ID, "planar") => {
            Some("Use a rectangle in the entity's local XY plane. Turn off to use a box.")
        }
        (WORLD_SELECTABLE_ID, "order") => Some("Lower values are visited first by Next."),
        (CHARACTER_MOTOR_3D_ID, _) => physics_3d::motor_field_description(field),
        _ => game::field_description(id, field),
    }
}

fn versioned_descriptor(id: &str, version: u32) -> Option<&'static ComponentDescriptor> {
    if id == SHARED_VISUAL_ID && version == SHARED_VISUAL_V1.version {
        return Some(&SHARED_VISUAL_V1);
    }
    if id == BOX_TRIGGER_3D_ID && version == physics_3d::BOX_TRIGGER_V1.version {
        return Some(&physics_3d::BOX_TRIGGER_V1);
    }
    descriptor(id)
        .filter(|schema| schema.version == version)
        .or_else(|| game::versioned_descriptor(id, version))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthoredComponent {
    #[serde(rename = "type")]
    id: String,
    version: u32,
    #[serde(default)]
    fields: Map<String, Value>,
    #[serde(default = "required_by_default")]
    required: bool,
}

fn required_by_default() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq)]
enum DecodedComponent {
    Opaque,
    Game,
    VisualOffset([f32; 3]),
    VisualYaw(f32),
    SharedVisual(Arc<SharedVisual>),
    CameraObstacle(Option<glam::Vec3>),
    ProjectedDecal(Arc<ProjectedDecal>),
    Outline(Outline),
    MovementTrail(MovementTrail),
    ProjectShader(Arc<crate::project_shaders::Binding>),
    FoliageWind(FoliageWind),
    FoliageDensity(FoliageDensity),
    Luau(Arc<luau::Binding>),
    Wasm(Arc<wasm::Binding>),
    CharacterBody2d(CharacterBody2d),
    RigidBody2d(RigidBody2d),
    Collider2d(Collider2d),
    TopDownMovement(TopDownMovement),
    CharacterMotor3d(CharacterMotorSettings3d),
    BoxCollider3d,
    BoxTrigger3d(Arc<BoxTrigger3d>),
    BoneTrigger3d(Arc<BoneTrigger3d>),
    RigidBody3d(RigidBody3d),
    PointerArea(PointerArea),
    WorldSelectable(i32),
    AnimationStateMachine(Arc<crate::AnimationStateMachine>),
    AnimationGraphBinding(Arc<crate::AnimationGraphBinding>),
    BehaviorStateMachine(Arc<crate::BehaviorStateMachine>),
    BehaviorGraphBinding(
        Arc<crate::BehaviorGraphBinding>,
        Option<Arc<crate::BehaviorStateMachine>>,
    ),
    SpriteAnimation(Arc<crate::SpriteAnimation>),
}

fn decode_animation_state_machine(fields: &Map<String, Value>) -> Result<DecodedComponent> {
    if fields.contains_key("graph") {
        let binding: crate::AnimationGraphBinding =
            serde_json::from_value(Value::Object(fields.clone()))?;
        binding.validate()?;
        return Ok(DecodedComponent::AnimationGraphBinding(Arc::new(binding)));
    }
    let machine: crate::AnimationStateMachine =
        serde_json::from_value(Value::Object(fields.clone()))?;
    machine.validate()?;
    Ok(DecodedComponent::AnimationStateMachine(Arc::new(machine)))
}

fn decode_sprite_animation(fields: &Map<String, Value>) -> Result<DecodedComponent> {
    let animation: crate::SpriteAnimation = serde_json::from_value(Value::Object(fields.clone()))?;
    animation.validate()?;
    Ok(DecodedComponent::SpriteAnimation(Arc::new(animation)))
}

fn decode_behavior_state_machine(fields: &Map<String, Value>) -> Result<DecodedComponent> {
    if fields.contains_key("graph") {
        let binding: crate::BehaviorGraphBinding =
            serde_json::from_value(Value::Object(fields.clone()))?;
        binding.validate()?;
        return Ok(DecodedComponent::BehaviorGraphBinding(
            Arc::new(binding),
            None,
        ));
    }
    let machine: crate::BehaviorStateMachine =
        serde_json::from_value(Value::Object(fields.clone()))?;
    machine.validate()?;
    Ok(DecodedComponent::BehaviorStateMachine(Arc::new(machine)))
}

#[derive(Clone, Debug)]
pub struct ComponentRecord {
    authored: Arc<AuthoredComponent>,
    decoded: DecodedComponent,
}

impl PartialEq for ComponentRecord {
    fn eq(&self, other: &Self) -> bool {
        self.authored == other.authored
            && (self.decoded == other.decoded
                || matches!(
                    (&self.decoded, &other.decoded),
                    (
                        DecodedComponent::BehaviorGraphBinding(..),
                        DecodedComponent::BehaviorGraphBinding(..)
                    )
                ))
    }
}

impl Serialize for ComponentRecord {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.authored.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ComponentRecord {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let authored = AuthoredComponent::deserialize(deserializer)?;
        Self::new(authored).map_err(serde::de::Error::custom)
    }
}

impl ComponentRecord {
    fn new(authored: AuthoredComponent) -> Result<Self> {
        validate_id(&authored.id)?;
        ensure!(
            authored.version > 0,
            "component {:?} schema version must be positive",
            authored.id
        );
        let decode = || -> Result<DecodedComponent> {
            validate_payload(&authored.fields)?;
            let Some(schema) = versioned_descriptor(&authored.id, authored.version) else {
                return Ok(DecodedComponent::Opaque);
            };
            let decoded = (schema.decode)(&authored.fields)?;
            if decoded == DecodedComponent::Game {
                game::validate_fields(schema, &authored.fields)?;
            }
            Ok(decoded)
        };
        let decoded = decode().map_err(|error| {
            anyhow::anyhow!(
                "component {:?} version {}: {error}",
                authored.id,
                authored.version
            )
        })?;
        Ok(Self {
            authored: Arc::new(authored),
            decoded,
        })
    }

    pub fn id(&self) -> &str {
        &self.authored.id
    }

    pub fn version(&self) -> u32 {
        self.authored.version
    }

    pub fn required(&self) -> bool {
        self.authored.required
    }

    pub fn descriptor(&self) -> Option<&'static ComponentDescriptor> {
        versioned_descriptor(self.id(), self.version())
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(crate) fn is_game_component(&self) -> bool {
        self.decoded == DecodedComponent::Game
    }

    pub fn fields(&self) -> &Map<String, Value> {
        &self.authored.fields
    }

    pub fn has_authored_field(&self, id: &str) -> bool {
        self.fields().contains_key(self.field_id(id))
    }

    pub fn field_descriptor(&self, id: &str) -> Option<&'static ComponentField> {
        let id = self.field_id(id);
        self.descriptor()?
            .fields
            .iter()
            .find(|field| field.id == id)
    }

    pub fn field(&self, field: &ComponentField) -> ComponentValue {
        let field = self.field_descriptor(field.id).unwrap_or(field);
        self.fields()
            .get(self.field_id(field.id))
            .and_then(|value| field.decode(value).ok())
            .unwrap_or_else(|| field.default.clone())
    }

    fn field_id<'a>(&self, id: &'a str) -> &'a str {
        if self.id() == SHARED_VISUAL_ID {
            return references::shared_visual_field_id(self.version(), id);
        }
        id
    }

    pub(crate) fn migrated(&self) -> Result<Option<Self>> {
        let Some(schema) = descriptor(self.id()).filter(|schema| schema.version > self.version())
        else {
            return Ok(None);
        };
        if self.decoded == DecodedComponent::Game {
            let mut candidate = (*self.authored).clone();
            game::migrate(&mut candidate)?;
            candidate.version = schema.version;
            return Self::new(candidate).map(Some);
        }
        let Some(migrate) = schema.migrate_from else {
            return Ok(None);
        };
        let mut candidate = (*self.authored).clone();
        if !migrate(&mut candidate) {
            return Ok(None);
        }
        candidate.version = schema.version;
        Self::new(candidate).map(Some)
    }
}

impl ComponentField {
    fn decode(&self, value: &Value) -> Result<ComponentValue> {
        let id = self.id;
        match self.kind {
            ComponentFieldKind::Bool => value
                .as_bool()
                .map(ComponentValue::Bool)
                .with_context(|| format!("field {id:?} must be a boolean")),
            ComponentFieldKind::Number { min, max, units } => {
                let number = value.as_f64().with_context(|| {
                    format!("field {id:?} must be a number in {min}..={max} {units}")
                })?;
                let rounded = number as f32;
                ensure!(
                    (f64::from(min)..=f64::from(max)).contains(&number)
                        || [min, max].into_iter().any(|bound| {
                            rounded == bound
                                && bound
                                    .to_string()
                                    .parse::<f64>()
                                    .is_ok_and(|decimal| decimal == number)
                        }),
                    "field {id:?} must be a finite number in {min}..={max} {units}"
                );
                Ok(ComponentValue::Number(rounded))
            }
            ComponentFieldKind::Integer { min, max } => {
                let number = value.as_f64().filter(|number| {
                    number.fract() == 0.0 && (f64::from(min)..=f64::from(max)).contains(number)
                });
                number
                    .map(|number| ComponentValue::Number(number as f32))
                    .with_context(|| {
                        format!("field {id:?} must be a whole number in {min}..={max}")
                    })
            }
            ComponentFieldKind::Asset { namespace } => Ok(self
                .decode_asset(value, namespace)?
                .map_or(ComponentValue::Unset, |asset| {
                    ComponentValue::Reference(asset.into())
                })),
            ComponentFieldKind::Entity => Ok(self
                .decode_entity_reference(value)?
                .map_or(ComponentValue::Unset, |id| {
                    ComponentValue::Reference(id.to_owned())
                })),
        }
    }
}

fn decode_visual_offset(fields: &Map<String, Value>) -> Result<DecodedComponent> {
    let mut values = VISUAL_OFFSET_FIELDS.map(|field| field.default);
    for (id, value) in fields {
        let index = VISUAL_OFFSET_FIELDS
            .iter()
            .position(|field| field.id == id)
            .with_context(|| format!("unknown field {id:?}; use enabled, x, y or z"))?;
        values[index] = VISUAL_OFFSET_FIELDS[index].decode(value)?;
    }
    let [
        ComponentValue::Bool(enabled),
        ComponentValue::Number(x),
        ComponentValue::Number(y),
        ComponentValue::Number(z),
    ] = values
    else {
        unreachable!("visual offset schema has invalid default types")
    };
    Ok(DecodedComponent::VisualOffset(if enabled {
        [x, y, z]
    } else {
        [0.0; 3]
    }))
}

fn decode_visual_yaw(fields: &Map<String, Value>) -> Result<DecodedComponent> {
    for id in fields.keys() {
        ensure!(id == VISUAL_YAW_FIELD.id, "unknown field {id:?}; use yaw");
    }
    let value = fields
        .get(VISUAL_YAW_FIELD.id)
        .map(|value| VISUAL_YAW_FIELD.decode(value))
        .transpose()?
        .unwrap_or(VISUAL_YAW_FIELD.default);
    let ComponentValue::Number(yaw) = value else {
        unreachable!("visual yaw schema has an invalid default type")
    };
    Ok(DecodedComponent::VisualYaw(yaw))
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(transparent)]
pub struct ComponentSet(Vec<ComponentRecord>);

impl<'de> Deserialize<'de> for ComponentSet {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let components = Self(Vec::deserialize(deserializer)?);
        components.validate().map_err(serde::de::Error::custom)?;
        Ok(components)
    }
}

impl ComponentSet {
    pub fn behavior_state_machine(&self) -> Option<&crate::BehaviorStateMachine> {
        self.get(BEHAVIOR_STATE_MACHINE_ID)?
            .behavior_state_machine()
    }

    pub fn behavior_graph_binding(&self) -> Option<&crate::BehaviorGraphBinding> {
        self.get(BEHAVIOR_STATE_MACHINE_ID)?
            .behavior_graph_binding()
    }

    pub(crate) fn effective_behavior_state_machine(&self) -> Option<&crate::BehaviorStateMachine> {
        match &self.get(BEHAVIOR_STATE_MACHINE_ID)?.decoded {
            DecodedComponent::BehaviorGraphBinding(_, Some(machine))
            | DecodedComponent::BehaviorStateMachine(machine) => Some(machine),
            _ => None,
        }
    }

    pub(crate) fn resolve_behavior_graph(
        &mut self,
        graphs: &std::collections::BTreeMap<zeph_asset::AssetId, crate::BehaviorStateMachine>,
    ) -> Result<()> {
        let Some(record) = self
            .0
            .iter_mut()
            .find(|row| row.id() == BEHAVIOR_STATE_MACHINE_ID)
        else {
            return Ok(());
        };
        if let DecodedComponent::BehaviorGraphBinding(binding, resolved) = &mut record.decoded {
            let graph = graphs
                .get(&binding.graph)
                .with_context(|| format!("missing gameplay graph asset {}", binding.graph))?;
            *resolved = Some(Arc::new(binding.resolve(graph)?));
        }
        Ok(())
    }

    pub(crate) fn clear_resolved_behavior_graph(&mut self) {
        for record in &mut self.0 {
            if let DecodedComponent::BehaviorGraphBinding(_, resolved) = &mut record.decoded {
                *resolved = None;
            }
        }
    }

    pub(crate) fn set_behavior_graph_binding(
        &mut self,
        binding: Option<&crate::BehaviorGraphBinding>,
    ) -> Result<()> {
        self.set_typed_component(BEHAVIOR_STATE_MACHINE_ID, binding)
    }

    pub(crate) fn set_behavior_state_machine(
        &mut self,
        machine: Option<&crate::BehaviorStateMachine>,
    ) -> Result<()> {
        self.set_typed_component(BEHAVIOR_STATE_MACHINE_ID, machine)
    }

    pub fn animation_state_machine(&self) -> Option<&crate::AnimationStateMachine> {
        match &self.get(ANIMATION_STATE_MACHINE_ID)?.decoded {
            DecodedComponent::AnimationStateMachine(machine) => Some(machine),
            _ => None,
        }
    }

    pub fn animation_graph_binding(&self) -> Option<&crate::AnimationGraphBinding> {
        match &self.get(ANIMATION_STATE_MACHINE_ID)?.decoded {
            DecodedComponent::AnimationGraphBinding(binding) => Some(binding),
            _ => None,
        }
    }

    pub fn has_animation_state_machine(&self) -> bool {
        self.get(ANIMATION_STATE_MACHINE_ID).is_some_and(|record| {
            matches!(
                &record.decoded,
                DecodedComponent::AnimationStateMachine(_)
                    | DecodedComponent::AnimationGraphBinding(_)
            )
        })
    }

    pub(crate) fn set_animation_graph_binding(
        &mut self,
        binding: Option<&crate::AnimationGraphBinding>,
    ) -> Result<()> {
        self.set_typed_component(ANIMATION_STATE_MACHINE_ID, binding)
    }

    pub(crate) fn set_animation_state_machine(
        &mut self,
        machine: Option<&crate::AnimationStateMachine>,
    ) -> Result<()> {
        self.set_typed_component(ANIMATION_STATE_MACHINE_ID, machine)
    }

    pub fn sprite_animation(&self) -> Option<&crate::SpriteAnimation> {
        self.sprite_animation_data().map(Arc::as_ref)
    }

    pub(crate) fn shared_sprite_animation(&self) -> Option<Arc<crate::SpriteAnimation>> {
        self.sprite_animation_data().cloned()
    }

    fn sprite_animation_data(&self) -> Option<&Arc<crate::SpriteAnimation>> {
        match &self.get(SPRITE_ANIMATION_ID)?.decoded {
            DecodedComponent::SpriteAnimation(animation) => Some(animation),
            _ => None,
        }
    }

    pub(crate) fn set_sprite_animation(
        &mut self,
        animation: Option<&crate::SpriteAnimation>,
    ) -> Result<()> {
        if let Some(animation) = animation {
            animation.validate()?;
        }
        self.set_typed_component(SPRITE_ANIMATION_ID, animation)
    }

    fn set_typed_component(&mut self, id: &str, value: Option<&impl Serialize>) -> Result<()> {
        let record = value
            .map(|value| {
                let Value::Object(fields) = serde_json::to_value(value)? else {
                    unreachable!("typed component serializes to a struct")
                };
                ComponentRecord::new(AuthoredComponent {
                    id: id.to_owned(),
                    version: 1,
                    fields,
                    required: true,
                })
            })
            .transpose()?;
        self.replace(id, record);
        self.validate()
    }

    pub(crate) fn script_property_assets(&self) -> impl Iterator<Item = &AssetId> {
        self.0.iter().flat_map(|record| match &record.decoded {
            DecodedComponent::Luau(binding) => binding.property_assets.as_slice(),
            DecodedComponent::Wasm(binding) => binding.property_assets.as_slice(),
            _ => &[],
        })
    }

    pub(crate) fn game_components(&self) -> impl Iterator<Item = &ComponentRecord> {
        self.iter()
            .filter(|record| record.decoded == DecodedComponent::Game)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &ComponentRecord> {
        self.0.iter()
    }

    pub fn get(&self, id: &str) -> Option<&ComponentRecord> {
        self.iter().find(|record| record.id() == id)
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.0.len() <= MAX_COMPONENTS,
            "an entity may have at most {MAX_COMPONENTS} components"
        );
        for (index, record) in self.0.iter().enumerate() {
            ensure!(
                !self.0[..index]
                    .iter()
                    .any(|earlier| earlier.id() == record.id()),
                "duplicate component type {:?}",
                record.id()
            );
        }
        if self.get(BOX_COLLIDER_2D_ID).is_some() {
            self.validate_collider_2d(BOX_COLLIDER_2D_ID)?;
        }
        ensure!(
            self.rigid_body_2d().is_none() || !self.rigid_body_2d_conflicts(RIGID_BODY_2D_ID),
            "Rigid Body 2D cannot share an entity with Character Body 2D or Top-Down Movement"
        );
        if self.rigid_body_3d().is_some()
            && let Some(reason) = self.rigid_body_3d_conflict(RIGID_BODY_3D_ID)
        {
            bail!("{reason}");
        }
        if self.box_trigger_3d().is_some()
            && let Some(reason) = self.box_trigger_3d_conflict(BOX_TRIGGER_3D_ID)
        {
            bail!("{reason}");
        }
        if self.bone_trigger_3d().is_some()
            && let Some(reason) = self.bone_trigger_3d_conflict(BONE_TRIGGER_3D_ID)
        {
            bail!("{reason}");
        }
        Ok(())
    }

    pub fn validate_runtime(&self) -> Result<()> {
        #[cfg(not(feature = "luau"))]
        if self
            .get(LUAU_SCRIPT_ID)
            .is_some_and(ComponentRecord::required)
            && let Some((source, _)) = self.active_luau()
        {
            bail!("script {source} requires a Luau-enabled build");
        }
        #[cfg(not(feature = "wasm"))]
        if self
            .get(WASM_SCRIPT_ID)
            .is_some_and(ComponentRecord::required)
            && let Some(source) = self.active_wasm()
        {
            bail!("Rust Script {source} requires a Wasm-enabled build");
        }
        for record in self.iter() {
            if record.required() && record.decoded == DecodedComponent::Opaque {
                bail!(
                    "required component {:?} schema version {} is unavailable; use a build that supports it or remove the component",
                    record.id(),
                    record.version()
                );
            }
        }
        Ok(())
    }

    pub fn set_present(&mut self, id: &str, present: bool) -> Result<()> {
        let registered = descriptor(id);
        if let Some(record) = self.get(id) {
            if present {
                ensure!(
                    record.descriptor().is_some(),
                    "component {id:?} schema version {} is unavailable",
                    record.version()
                );
            } else {
                self.replace(id, None);
            }
            return Ok(());
        }
        let schema =
            registered.with_context(|| format!("component type {id:?} is not registered"))?;
        if present {
            self.validate_collider_2d(id)?;
            ensure!(
                !self.rigid_body_2d_conflicts(id),
                "Rigid Body 2D cannot share an entity with Character Body 2D or Top-Down Movement"
            );
            if let Some(reason) = self
                .box_trigger_3d_conflict(id)
                .or_else(|| self.bone_trigger_3d_conflict(id))
                .or_else(|| self.rigid_body_3d_conflict(id))
            {
                bail!("{reason}");
            }
            ensure!(
                self.0.len() < MAX_COMPONENTS,
                "an entity may have at most {MAX_COMPONENTS} components"
            );
            if id == BEHAVIOR_STATE_MACHINE_ID {
                return self
                    .set_behavior_state_machine(Some(&crate::BehaviorStateMachine::default()));
            }
            let record = ComponentRecord::new(AuthoredComponent {
                id: schema.id.to_owned(),
                version: schema.version,
                fields: Map::new(),
                required: true,
            })?;
            self.0.push(record);
        }
        Ok(())
    }

    pub fn set_field(
        &mut self,
        id: &str,
        field_id: &str,
        value: Option<ComponentValue>,
    ) -> Result<()> {
        self.edit_fields(id, [(field_id, value.as_ref())].into_iter())
    }

    pub fn set_fields(&mut self, id: &str, fields: &ComponentFieldEdits) -> Result<()> {
        self.edit_fields(
            id,
            fields
                .iter()
                .map(|(key, value)| (key.as_str(), value.as_ref())),
        )
    }

    fn edit_fields<'a>(
        &mut self,
        id: &str,
        edits: impl ExactSizeIterator<Item = (&'a str, Option<&'a ComponentValue>)>,
    ) -> Result<()> {
        let record = self
            .get(id)
            .with_context(|| format!("component {id:?} is absent"))?;
        let schema = record.descriptor().with_context(|| {
            format!(
                "component {id:?} schema version {} is unavailable",
                record.version()
            )
        })?;
        let script_namespace = match id {
            LUAU_SCRIPT_ID => Some("script"),
            WASM_SCRIPT_ID => Some("plugin"),
            _ => None,
        };
        let max_edits = schema.fields.len() + script_namespace.map_or(0, |_| MAX_PROPERTIES);
        ensure!(
            edits.len() != 0 && edits.len() <= max_edits,
            "component {id:?} expects 1 to {max_edits} field edits"
        );
        let mut seen = (edits.len() > 1).then(HashSet::new);
        let mut authored = None;
        for (requested, value) in edits {
            let field_id = record.field_id(requested);
            ensure!(
                seen.as_mut().is_none_or(|seen| seen.insert(field_id)),
                "component {id:?} edits field {field_id:?} more than once"
            );
            let json = value
                .map(|value| {
                    ensure!(
                        !matches!(value, ComponentValue::Number(number) if !number.is_finite()),
                        "component {id:?}: field {field_id:?} must have a finite value"
                    );
                    Ok::<_, anyhow::Error>(serde_json::to_value(value)?)
                })
                .transpose()?;
            if field_id.starts_with(OVERRIDE_PREFIX)
                && let Some(namespace) = script_namespace
            {
                script_properties::validate_override_key(field_id, namespace)?;
                if let Some(value) = &json {
                    script_properties::decode_value(value)?;
                }
            } else {
                let field = schema
                    .fields
                    .iter()
                    .find(|field| field.id == field_id)
                    .with_context(|| format!("unknown field {requested:?} on component {id:?}"))?;
                if let (Some(value), Some(json)) = (value, &json) {
                    field
                        .decode(json)
                        .map_err(|error| anyhow::anyhow!("component {id:?}: {error}"))?;
                    if !matches!(value, ComponentValue::Unset) && record.field(field) == *value {
                        continue;
                    }
                }
            }
            let replacement = json.filter(|value| !value.is_null());
            if record.fields().get(field_id) == replacement.as_ref() {
                continue;
            }
            let draft = authored.get_or_insert_with(|| (*record.authored).clone());
            if let Some(json) = replacement {
                draft.fields.insert(field_id.to_owned(), json);
            } else {
                draft.fields.remove(field_id);
            }
        }
        if let Some(authored) = authored {
            let replacement = ComponentRecord::new(authored)?;
            self.replace(id, Some(replacement));
        }
        Ok(())
    }

    pub fn replace(&mut self, id: &str, replacement: Option<ComponentRecord>) {
        if let Some(replacement) = &replacement {
            assert_eq!(id, replacement.id());
        }
        if let Some(index) = self.0.iter().position(|record| record.id() == id) {
            match replacement {
                Some(replacement) => self.0[index] = replacement,
                None => {
                    self.0.remove(index);
                }
            }
        } else if let Some(replacement) = replacement {
            self.0.push(replacement);
        }
    }

    pub fn visual_offset(&self) -> [f32; 3] {
        self.iter()
            .find_map(|record| match record.decoded {
                DecodedComponent::VisualOffset(offset) => Some(offset),
                _ => None,
            })
            .unwrap_or([0.0; 3])
    }

    pub fn visual_yaw(&self) -> f32 {
        self.iter()
            .find_map(|record| match record.decoded {
                DecodedComponent::VisualYaw(yaw) => Some(yaw),
                _ => None,
            })
            .unwrap_or(0.0)
    }
}

fn decode_script_override_asset(
    id: &str,
    value: &Value,
    script_namespace: &str,
) -> Result<Option<AssetId>> {
    let decode = || -> Result<Option<AssetId>> {
        script_properties::validate_override_key(id, script_namespace)?;
        match script_properties::decode_value(value)? {
            ComponentValue::Script(ScriptValue::Asset(asset)) => Ok(asset),
            _ => Ok(None),
        }
    };
    decode().with_context(|| format!("script property {id:?}"))
}

pub(crate) use game::{attach_game_component, inspect_game_components};
pub(crate) fn script_fields(component: &str) -> Vec<(&'static ComponentField, NativeField)> {
    match component {
        MOVEMENT_TRAIL_ID => trail::script_fields().collect(),
        _ => game::script_fields(component),
    }
}

pub fn documented_script_fields() -> impl Iterator<Item = (NativeField, Option<&'static str>)> {
    descriptors()
        .iter()
        .flat_map(|schema| script_fields(schema.id))
        .map(|(_, field)| (field, field_description(field.component, field.id)))
}
#[cfg(any(feature = "luau", feature = "wasm"))]
pub(crate) use game::{bind_game_script_fields, prepare_spawn_game_component};

pub(crate) fn validate_id(id: &str) -> Result<()> {
    ensure!(
        id.len() <= MAX_ID_BYTES,
        "component type exceeds {MAX_ID_BYTES} bytes"
    );
    let valid_segment = |part: &str| {
        !part.is_empty()
            && part.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
            })
    };
    ensure!(
        id.split_once('/')
            .is_some_and(|(namespace, name)| valid_segment(namespace) && valid_segment(name)),
        "invalid component type {id:?}; expected a lowercase namespace/name identifier"
    );
    Ok(())
}

fn validate_payload(fields: &Map<String, Value>) -> Result<()> {
    fn visit(value: &Value, depth: usize, nodes: &mut usize) -> Result<()> {
        ensure!(
            depth <= MAX_PAYLOAD_DEPTH,
            "field data exceeds {MAX_PAYLOAD_DEPTH} levels"
        );
        *nodes += 1;
        ensure!(
            *nodes <= MAX_PAYLOAD_NODES,
            "field data exceeds {MAX_PAYLOAD_NODES} values"
        );
        match value {
            Value::Array(values) => {
                for value in values {
                    visit(value, depth + 1, nodes)?;
                }
            }
            Value::Object(object) => {
                for value in object.values() {
                    visit(value, depth + 1, nodes)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    let mut nodes = 0;
    for value in fields.values() {
        visit(value, 1, &mut nodes)?;
    }
    serde_json::to_writer(PayloadBudget(MAX_PAYLOAD_BYTES), fields)?;
    Ok(())
}

struct PayloadBudget(usize);

impl Write for PayloadBudget {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self.0.checked_sub(bytes.len()).ok_or_else(|| {
            io::Error::other(format!("field data exceeds {MAX_PAYLOAD_BYTES} JSON bytes"))
        })?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests;

use mlua::{AnyUserData, Lua, LuaString, MetaMethod, Table, UserData, UserDataMethods, Value};
use zeph_gameplay::{
    properties::{PropertyKey, PropertyValue},
    runtime_entities::{RayQuery3d, RuntimeEntity, host},
    script_properties::ValueRef,
};

use crate::entity_properties::{entity_value, script_value, to_entity_value};

pub(super) struct Entity(pub(super) RuntimeEntity);

impl UserData for Entity {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("translation", |lua, this, ()| {
            host::translation(this.0).map_or(Ok(Value::Nil), |value| {
                script_value(lua, ValueRef::Vector3(value))
            })
        });
        for (name, field) in [
            ("set_translation", PropertyKey::Translation),
            ("set_rotation_degrees", PropertyKey::RotationDegrees),
            ("set_scale", PropertyKey::Scale),
        ] {
            methods.add_method(name, move |_, this, value: Table| {
                Ok(
                    host::set_property(this.0, field, PropertyValue::Vector3(vector(value)?))
                        .is_ok(),
                )
            });
        }
        methods.add_method("set_outline_enabled", |_, this, enabled: bool| {
            Ok(host::set_outline_enabled(this.0, enabled))
        });
        methods.add_method("child", |_, this, index: Value| {
            let index = match index {
                Value::Integer(index) => u32::try_from(index).ok(),
                Value::Number(index)
                    if (1.0..=f64::from(u32::MAX)).contains(&index) && index.fract() == 0.0 =>
                {
                    Some(index as u32)
                }
                _ => None,
            };
            Ok(index
                .and_then(|index| index.checked_sub(1))
                .and_then(|index| host::child(this.0, index as usize))
                .map(Self))
        });
        methods.add_method("component", |_, this, id: Value| {
            let Value::String(id) = id else {
                return Err(mlua::Error::runtime("native component ID must be a string"));
            };
            let id = id.to_str()?;
            Ok(host::has_component(this.0, &id).then(|| Component {
                entity: this.0,
                kind: ComponentKind::Native(id.as_ref().into()),
            }))
        });
        methods.add_meta_method(MetaMethod::Index, |_, this, name: LuaString| {
            let (kind, presence) = match name.as_bytes().as_ref() {
                b"transform" => (ComponentKind::Transform, PropertyKey::Translation),
                b"outline" => (ComponentKind::Outline, PropertyKey::OutlineEnabled),
                _ => return Ok(None),
            };
            Ok(host::property(this.0, presence).map(|_| Component {
                entity: this.0,
                kind,
            }))
        });
        methods.add_meta_method(MetaMethod::NewIndex, |_, _, _: (Value, Value)| {
            Err::<(), _>(mlua::Error::runtime("runtime entity handle is read-only"))
        });
        methods.add_meta_method(MetaMethod::Eq, |_, this, other: AnyUserData| {
            Ok(other.borrow::<Self>().is_ok_and(|other| this.0 == other.0))
        });
    }
}

enum ComponentKind {
    Transform,
    Outline,
    Native(Box<str>),
}

impl ComponentKind {
    fn id(&self) -> &str {
        match self {
            Self::Transform => "zeph/transform",
            Self::Outline => "zeph/outline",
            Self::Native(id) => id,
        }
    }
}

struct Component {
    entity: RuntimeEntity,
    kind: ComponentKind,
}

impl UserData for Component {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::Index, |lua, this, name: LuaString| {
            let name = name.to_str()?;
            let id = this.kind.id();
            if matches!(this.kind, ComponentKind::Native(_)) {
                let text = host::with_component_text(this.entity, id, &name, |text| {
                    text.map(|text| lua.create_string(text)).transpose()
                })?;
                return match text {
                    Some(text) => Ok(Value::String(text)),
                    None => entity_value(lua, host::component_property(this.entity, id, &name)),
                };
            }
            let value =
                PropertyKey::resolve(id, &name).and_then(|key| host::property(this.entity, key));
            entity_value(lua, value)
        });
        methods.add_meta_method(
            MetaMethod::NewIndex,
            |_, this, (name, value): (LuaString, Value)| {
                let name = name.to_str()?;
                let id = this.kind.id();
                let value = to_entity_value(value)?;
                let result = if matches!(this.kind, ComponentKind::Native(_)) {
                    host::set_component_property(this.entity, id, &name, value)
                } else {
                    let key = PropertyKey::resolve(id, &name).ok_or_else(|| {
                        mlua::Error::runtime(format!("unknown runtime entity property {name:?}"))
                    })?;
                    host::set_property(this.entity, key, value)
                };
                result.map_err(mlua::Error::runtime)
            },
        );
    }
}

pub(super) fn install(lua: &Lua, globals: &Table) -> mlua::Result<()> {
    let physics = lua.create_table_with_capacity(0, 1)?;
    physics.raw_set("raycast3d", lua.create_function(raycast3d)?)?;
    physics.set_readonly(true);
    globals.raw_set("physics", physics)?;

    let world = lua.create_table_with_capacity(0, 2)?;
    world.raw_set("spawn", lua.create_function(spawn)?)?;
    world.raw_set(
        "despawn",
        lua.create_function(|_, entity: AnyUserData| {
            Ok(entity
                .borrow::<Entity>()
                .is_ok_and(|entity| host::despawn_prefab(entity.0)))
        })?,
    )?;
    world.set_readonly(true);
    globals.raw_set("world", world)
}

fn spawn(
    _: &Lua,
    (prefab, position): (Option<mlua::LuaString>, Table),
) -> mlua::Result<(Option<Entity>, Option<&'static str>)> {
    let Some(prefab) = prefab else {
        return Ok((None, Some("no prefab is assigned")));
    };
    let prefab = prefab.to_str()?;
    let result = host::spawn_prefab(prefab.as_ref(), vector(position)?);
    Ok(match result {
        Ok(entity) => (Some(Entity(entity)), None),
        Err(error) => (None, Some(error.message())),
    })
}

fn raycast3d(
    lua: &Lua,
    (origin, direction, distance, options): (Table, Table, f32, Option<Table>),
) -> mlua::Result<(Option<Table>, Option<&'static str>)> {
    let mut query = RayQuery3d::new(vector(origin)?, vector(direction)?, distance);
    if let Some(options) = options {
        query.mask = options
            .raw_get::<Option<u32>>("mask")?
            .unwrap_or(query.mask);
        query.include_sensors = options
            .raw_get::<Option<bool>>("include_sensors")?
            .unwrap_or(query.include_sensors);
        query.exclude_self = options
            .raw_get::<Option<bool>>("exclude_self")?
            .unwrap_or(query.exclude_self);
    }
    let hit = match host::cast_ray_3d(query) {
        Ok(Some(hit)) => hit,
        Ok(None) => return Ok((None, None)),
        Err(zeph_gameplay::runtime_entities::RayError::Unavailable) => {
            return Ok((None, Some("scene ray queries are unavailable")));
        }
        Err(zeph_gameplay::runtime_entities::RayError::InvalidQuery) => {
            return Ok((None, Some("invalid 3D ray")));
        }
    };
    let result = lua.create_table_with_capacity(0, 4)?;
    if let Some(entity) = hit.entity {
        result.raw_set("entity", Entity(entity))?;
    }
    result.raw_set(
        "position",
        script_value(lua, ValueRef::Vector3(hit.position))?,
    )?;
    result.raw_set("normal", script_value(lua, ValueRef::Vector3(hit.normal))?)?;
    result.raw_set("distance", hit.distance)?;
    result.set_readonly(true);
    Ok((Some(result), None))
}

fn vector(table: Table) -> mlua::Result<[f32; 3]> {
    let coordinate = |axis| match table.raw_get::<Value>(axis)? {
        Value::Number(value) => Ok(value as f32),
        Value::Integer(value) => Ok(value as f32),
        _ => Err(mlua::Error::runtime("expected numeric x, y and z")),
    };
    Ok([coordinate("x")?, coordinate("y")?, coordinate("z")?])
}

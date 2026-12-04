use mlua::{AnyUserData, Lua, LuaString, MetaMethod, Table, UserData, UserDataMethods, Value};
use zeph_gameplay::{
    properties::{PropertyKey, ReferenceFrame},
    script_properties::{Instance, ValueRef},
};

use super::entity_properties::{entity_value, to_entity_value, with_update_references};

pub(super) fn install(
    lua: &Lua,
    env: &Table,
    declared: Option<&Instance>,
) -> mlua::Result<ReferenceFrame> {
    let Some(instance) = declared.filter(|instance| {
        instance
            .fields()
            .any(|(_, value)| matches!(value, ValueRef::Entity(_)))
    }) else {
        return Ok(ReferenceFrame::default());
    };
    let frame = ReferenceFrame::from_instance(Some(instance));
    let mut handles = Vec::with_capacity(frame.target_ids().len());
    for slot in 0..frame.target_ids().len() {
        handles.push(lua.create_userdata(Entity {
            slot,
            transform: lua.create_userdata(Component {
                slot,
                id: "zeph/transform",
            })?,
            outline: lua.create_userdata(Component {
                slot,
                id: "zeph/outline",
            })?,
        })?);
    }
    let entities = lua.create_table_with_capacity(0, handles.len())?;
    for (name, value) in instance.fields() {
        if matches!(value, ValueRef::Entity(Some(_)))
            && let Some(slot) = frame.slot(name)
        {
            entities.raw_set(name, handles[slot].clone())?;
        }
    }
    entities.set_readonly(true);
    env.raw_set("entities", entities)?;
    Ok(frame)
}

struct Entity {
    slot: usize,
    transform: AnyUserData,
    outline: AnyUserData,
}

impl UserData for Entity {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_function("component", |lua, (entity, id): (AnyUserData, Value)| {
            let slot = entity.borrow::<Self>()?.slot;
            let Value::String(id) = id else {
                return Err(mlua::Error::runtime("native component ID must be a string"));
            };
            let id = id.to_str()?;
            if !with_update_references(lua, |frame| frame.has_native_component(slot, &id))? {
                return Ok(None);
            }
            if let Some(component) = entity.named_user_value::<Option<AnyUserData>>(&id)? {
                return Ok(Some(component));
            }
            let component = lua.create_userdata(NativeComponent {
                slot,
                id: id.as_ref().into(),
            })?;
            entity.set_named_user_value(&id, component.clone())?;
            Ok(Some(component))
        });
        methods.add_meta_method(MetaMethod::Index, |lua, entity, name: LuaString| match name
            .as_bytes()
            .as_ref()
        {
            b"transform" => {
                with_update_references(lua, |_| Value::UserData(entity.transform.clone()))
            }
            b"outline" => with_update_references(lua, |frame| {
                if frame
                    .get(entity.slot, PropertyKey::OutlineEnabled)
                    .is_some()
                {
                    Value::UserData(entity.outline.clone())
                } else {
                    Value::Nil
                }
            }),
            _ => Ok(Value::Nil),
        });
        methods.add_meta_method(MetaMethod::NewIndex, |_, _, _: (Value, Value)| {
            Err::<(), _>(mlua::Error::runtime(
                "referenced entity handle is read-only",
            ))
        });
    }
}

struct Component {
    slot: usize,
    id: &'static str,
}

impl UserData for Component {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::Index, |lua, component, name: LuaString| {
            let key = PropertyKey::resolve(component.id, &name.to_str()?);
            let value = with_update_references(lua, |frame| {
                let Some(key) = key else { return Ok(None) };
                let value = frame.get(component.slot, key);
                if value.is_none() && !key.is_outline() {
                    return Err(mlua::Error::runtime("referenced entity is unavailable"));
                }
                Ok(value)
            })??;
            entity_value(lua, value)
        });
        methods.add_meta_method(
            MetaMethod::NewIndex,
            |lua, component, (name, value): (LuaString, Value)| {
                let name = name.to_str()?;
                let key = PropertyKey::resolve(component.id, &name).ok_or_else(|| {
                    mlua::Error::runtime(format!("unknown referenced entity property {name:?}"))
                })?;
                let value = to_entity_value(value)?;
                with_update_references(lua, |frame| frame.set(component.slot, key, value))?
                    .map_err(mlua::Error::runtime)
            },
        );
    }
}

struct NativeComponent {
    slot: usize,
    id: Box<str>,
}

impl UserData for NativeComponent {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::Index, |lua, component, name: LuaString| {
            let name = name.to_str()?;
            with_update_references(lua, |frame| {
                let Some(field) = frame.native_field(component.slot, &component.id, &name) else {
                    return Ok(Value::Nil);
                };
                if let Some(text) = frame.native_text(component.slot, field) {
                    return Ok(Value::String(lua.create_string(text)?));
                }
                entity_value(lua, frame.native_get(component.slot, field))
            })?
        });
        methods.add_meta_method(
            MetaMethod::NewIndex,
            |lua, component, (name, value): (LuaString, Value)| {
                let name = name.to_str()?;
                with_update_references(lua, |frame| {
                    let field = frame
                        .native_field(component.slot, &component.id, &name)
                        .ok_or_else(|| {
                            mlua::Error::runtime(format!(
                                "unknown or unavailable native component field {name:?}"
                            ))
                        })?;
                    if frame.native_text(component.slot, field).is_some() {
                        return Err(mlua::Error::runtime(
                            "referenced component field is read-only",
                        ));
                    }
                    frame
                        .native_set(component.slot, field, to_entity_value(value)?)
                        .map_err(mlua::Error::runtime)
                })?
            },
        );
    }
}

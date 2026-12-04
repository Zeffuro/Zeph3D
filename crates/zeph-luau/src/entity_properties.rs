use mlua::{Lua, LuaString, MetaMethod, Table, UserData, UserDataMethods, Value};
use zeph_gameplay::properties::{EntityProperties, PropertyKey, PropertyValue, ReferenceFrame};
use zeph_gameplay::script_properties::{
    COMPONENT_ID, Instance, Rule, Slot, Value as DeclaredValue, ValueRef,
};

#[derive(Clone, Copy)]
enum Binding {
    Entity(PropertyKey),
    Declared(Slot),
}

struct Access {
    binding: bool,
    used: bool,
    bound_basis: bool,
    active: bool,
    current: Option<EntityProperties>,
    declared: Option<Instance>,
    references: ReferenceFrame,
    wrote_translation: bool,
    wrote_outline: bool,
}

pub(super) fn install(lua: &Lua, env: &Table, declared: Option<&Instance>) -> mlua::Result<()> {
    let references = super::entity_references::install(lua, env, declared)?;
    lua.set_app_data(Access {
        binding: true,
        used: false,
        bound_basis: false,
        active: false,
        current: None,
        declared: None,
        references,
        wrote_translation: false,
        wrote_outline: false,
    });
    if declared.is_some() {
        env.raw_set("script", DeclaredFields)?;
    }
    env.raw_set(
        "property",
        lua.create_function(|lua, (component, field): (String, String)| {
            let mut access = lua.app_data_mut::<Access>().expect("property bindings");
            if !access.binding {
                return Err(mlua::Error::runtime(
                    "bind property handles before returning the update function",
                ));
            }
            if component == COMPONENT_ID
                && let Some(slot) = access
                    .declared
                    .as_ref()
                    .and_then(|instance| instance.slot(&field))
            {
                Ok(Binding::Declared(slot))
            } else if let Some(key) = PropertyKey::resolve(&component, &field) {
                access.used = true;
                access.bound_basis |=
                    matches!(key, PropertyKey::RotationDegrees | PropertyKey::Scale);
                Ok(Binding::Entity(key))
            } else {
                Err(mlua::Error::runtime(format!(
                    "unknown runtime property {component}.{field}"
                )))
            }
        })?,
    )
}

pub(super) fn bind_declared(lua: &Lua, fields: Option<Instance>) {
    lua.app_data_mut::<Access>()
        .expect("property bindings")
        .declared = fields;
}

pub(super) fn finish_binding(lua: &Lua) -> (bool, bool, Option<usize>) {
    let mut access = lua.app_data_mut::<Access>().expect("property bindings");
    access.binding = false;
    (
        access.used,
        access.bound_basis,
        access.declared.as_ref().map(Instance::revision),
    )
}

pub(super) fn begin(lua: &Lua, snapshot: Option<EntityProperties>) {
    let mut access = lua.app_data_mut::<Access>().expect("property bindings");
    access.active = true;
    access.current = snapshot;
    access.references.discard();
    if let Some(instance) = &mut access.declared {
        instance.finish(false);
    }
    access.wrote_translation = false;
    access.wrote_outline = false;
}

pub(super) fn finish(
    lua: &Lua,
    legacy_move: bool,
    legacy_outline: bool,
) -> Result<Option<EntityProperties>, crate::Error> {
    let mut access = lua.app_data_mut::<Access>().expect("property bindings");
    access.active = false;
    let result = access.current.take();
    if (legacy_move && access.wrote_translation) || (legacy_outline && access.wrote_outline) {
        return Err(crate::Error::InvalidBatch(
            "property is already written by another command in this tick",
        ));
    }
    Ok(result)
}

pub(super) fn complete_declared(lua: &Lua, commit: bool) {
    let mut access = lua.app_data_mut::<Access>().expect("property bindings");
    access.active = false;
    access.current = None;
    if let Some(instance) = &mut access.declared {
        instance.finish(commit);
    }
    if !commit {
        access.references.discard();
    }
}

pub(super) fn with_references<R>(lua: &Lua, f: impl FnOnce(&mut ReferenceFrame) -> R) -> R {
    let mut access = lua.app_data_mut::<Access>().expect("property bindings");
    f(&mut access.references)
}

pub(super) fn with_update_references<R>(
    lua: &Lua,
    f: impl FnOnce(&mut ReferenceFrame) -> R,
) -> mlua::Result<R> {
    let mut access = lua.app_data_mut::<Access>().expect("property bindings");
    if !access.active {
        return Err(mlua::Error::runtime(
            "referenced entity properties require an attached entity update",
        ));
    }
    Ok(f(&mut access.references))
}

pub(super) fn refresh_declared(
    lua: &Lua,
    properties: &Table,
    revision: &mut usize,
) -> mlua::Result<()> {
    let access = lua.app_data_ref::<Access>().expect("property bindings");
    let instance = access.declared.as_ref().expect("declared property binding");
    if *revision != instance.revision() {
        properties.set_readonly(false);
        let result = instance
            .fields()
            .try_for_each(|(name, value)| properties.raw_set(name, script_value(lua, value)?));
        properties.set_readonly(true);
        result?;
        *revision = instance.revision();
    }
    Ok(())
}

struct DeclaredFields;

impl UserData for DeclaredFields {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::Index, |lua, _, field: LuaString| {
            let access = lua.app_data_ref::<Access>().expect("property bindings");
            let instance = access
                .declared
                .as_ref()
                .filter(|_| access.active)
                .ok_or_else(|| {
                    mlua::Error::runtime("script property reads require an attached entity update")
                })?;
            instance
                .slot(&field.to_str()?)
                .map_or(Ok(Value::Nil), |slot| script_value(lua, instance.get(slot)))
        });
        methods.add_meta_method(
            MetaMethod::NewIndex,
            |lua, _, (field, value): (LuaString, Value)| {
                let mut access = lua.app_data_mut::<Access>().expect("property bindings");
                let active = access.active;
                let instance = access.declared.as_mut().filter(|_| active).ok_or_else(|| {
                    mlua::Error::runtime("script property writes require an attached entity update")
                })?;
                let name = field.to_str()?;
                let slot = instance.slot(&name).ok_or_else(|| {
                    mlua::Error::runtime(format!("unknown declared script property {name:?}"))
                })?;
                set_declared(instance, slot, value)
            },
        );
    }
}

impl UserData for Binding {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("get", |lua, binding, ()| {
            let access = lua.app_data_ref::<Access>().expect("property bindings");
            let error = || mlua::Error::runtime("property reads require an attached entity update");
            if !access.active {
                return Err(error());
            }
            match *binding {
                Binding::Declared(slot) => {
                    script_value(lua, access.declared.as_ref().ok_or_else(error)?.get(slot))
                }
                Binding::Entity(key) => {
                    entity_value(lua, access.current.ok_or_else(error)?.get(key))
                }
            }
        });
        methods.add_method("set", |lua, binding, value: Value| {
            let mut access = lua.app_data_mut::<Access>().expect("property bindings");
            let error =
                || mlua::Error::runtime("property writes require an attached entity update");
            if !access.active {
                return Err(error());
            }
            let key = match *binding {
                Binding::Declared(slot) => {
                    let instance = access.declared.as_mut().ok_or_else(error)?;
                    return set_declared(instance, slot, value);
                }
                Binding::Entity(key) => key,
            };
            let value = to_entity_value(value)?;
            let entity = access.current.as_mut().ok_or_else(error)?;
            entity.set(key, value).map_err(mlua::Error::runtime)?;
            access.wrote_translation |= key == PropertyKey::Translation;
            access.wrote_outline |= key.is_outline();
            Ok(())
        });
    }
}

pub(super) fn entity_value(lua: &Lua, value: Option<PropertyValue>) -> mlua::Result<Value> {
    match value {
        None => Ok(Value::Nil),
        Some(PropertyValue::Bool(value)) => Ok(Value::Boolean(value)),
        Some(PropertyValue::Number(value)) => Ok(Value::Number(value.into())),
        Some(PropertyValue::Vector3(value)) => script_value(lua, ValueRef::Vector3(value)),
    }
}

pub(super) fn to_entity_value(value: Value) -> mlua::Result<PropertyValue> {
    Ok(match value {
        Value::Boolean(value) => PropertyValue::Bool(value),
        Value::Table(table) if !table.has_metatable() => PropertyValue::Vector3(vector(table)?),
        value => PropertyValue::Number(number(value)?),
    })
}

fn set_declared(instance: &mut Instance, slot: Slot, value: Value) -> mlua::Result<()> {
    let rule = instance.rule(slot);
    instance
        .set(slot, from_lua(rule, value)?)
        .map_err(mlua::Error::runtime)
}

pub(super) fn script_value(lua: &Lua, value: ValueRef<'_>) -> mlua::Result<Value> {
    Ok(match value {
        ValueRef::Number(value) => Value::Number(value.into()),
        ValueRef::Bool(value) => Value::Boolean(value),
        ValueRef::Integer(value) => Value::Integer(value.into()),
        ValueRef::String(value)
        | ValueRef::Entity(Some(value))
        | ValueRef::Asset(Some(value))
        | ValueRef::Prefab(Some(value)) => Value::String(lua.create_string(value)?),
        ValueRef::Entity(None) | ValueRef::Asset(None) | ValueRef::Prefab(None) => Value::Nil,
        ValueRef::Vector3(value) => {
            let table = lua.create_table_with_capacity(0, 3)?;
            for (axis, component) in ["x", "y", "z"].into_iter().zip(value) {
                table.raw_set(axis, component)?;
            }
            table.set_readonly(true);
            Value::Table(table)
        }
    })
}

fn from_lua(rule: Rule, value: Value) -> mlua::Result<DeclaredValue> {
    let type_error = || mlua::Error::runtime("value does not match the declared property type");
    Ok(match (rule, value) {
        (Rule::Bool, Value::Boolean(value)) => DeclaredValue::Bool(value),
        (Rule::Number(_), value) => DeclaredValue::Number(number(value)?),
        (Rule::Integer(_), Value::Integer(value)) => {
            DeclaredValue::Integer(i32::try_from(value).map_err(|_| type_error())?)
        }
        (Rule::Integer(_), Value::Number(value))
            if value.fract() == 0.0
                && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&value) =>
        {
            DeclaredValue::Integer(value as i32)
        }
        (Rule::String, Value::String(value)) => DeclaredValue::String(value.to_str()?.to_string()),
        (Rule::Vector3, Value::Table(table)) if !table.has_metatable() => {
            DeclaredValue::Vector3(vector(table)?)
        }
        (Rule::Entity | Rule::Asset | Rule::Prefab, _) => {
            return Err(mlua::Error::runtime("declared property is read-only"));
        }
        _ => return Err(type_error()),
    })
}

fn number(value: Value) -> mlua::Result<f32> {
    match value {
        Value::Number(v) => Ok(v as f32),
        Value::Integer(v) => Ok(v as f32),
        _ => Err(mlua::Error::runtime("expected a property number")),
    }
}

fn vector(table: Table) -> mlua::Result<[f32; 3]> {
    let mut result = [None; 3];
    for pair in table.pairs::<Value, Value>() {
        let (key, value) = pair?;
        let axis = match key.as_string().map(|name| name.as_bytes()) {
            Some(k) if k.as_ref() == b"x" => 0,
            Some(k) if k.as_ref() == b"y" => 1,
            Some(k) if k.as_ref() == b"z" => 2,
            _ => return Err(mlua::Error::runtime("expected vector3 with x, y and z")),
        };
        result[axis] = Some(number(value)?);
    }
    match result {
        [Some(x), Some(y), Some(z)] => Ok([x, y, z]),
        _ => Err(mlua::Error::runtime("expected vector3 with x, y and z")),
    }
}

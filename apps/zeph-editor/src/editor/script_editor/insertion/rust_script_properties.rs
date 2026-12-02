pub mod props {
    use super::entity_properties;
    pub use super::entity_properties::{TEXT_CAPACITY, Text, Value};

    const COMPONENT: &str = "zeph/script-properties";

    pub fn get(field: &str) -> Option<Value> {
        entity_properties::get(COMPONENT, field)
    }

    pub fn set(field: &str, value: Value) -> bool {
        entity_properties::set(COMPONENT, field, value)
    }

    pub fn get_text<'a>(field: &str, output: &'a mut [u8]) -> Option<Text<'a>> {
        entity_properties::get_text(COMPONENT, field, output)
    }

    pub fn set_text(field: &str, value: &str) -> bool {
        entity_properties::set_text(COMPONENT, field, value)
    }
}

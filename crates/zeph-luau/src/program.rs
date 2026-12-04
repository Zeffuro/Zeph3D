use mlua::chunk::Compiler;

use super::{Error, MAX_SOURCE_BYTES, vm_detail};

pub struct SpawnedProgram {
    name: String,
    bytecode: Vec<u8>,
}

impl SpawnedProgram {
    /// Prepare a source script for fresh, interpreted instances.
    pub fn compile(name: &str, source: &str) -> Result<Self, Error> {
        validate(source)?;
        let bytecode = compiler()
            .compile(source)
            .map_err(|error| vm_detail("compile", &format!("{name}: {error}")))?;
        Ok(Self {
            name: name.to_owned(),
            bytecode,
        })
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }

    pub(super) fn bytecode(&self) -> &[u8] {
        &self.bytecode
    }
}

pub(super) fn compiler() -> Compiler {
    Compiler::new().set_optimization_level(2)
}

pub(super) fn validate(source: &str) -> Result<(), Error> {
    if source.trim().is_empty() || source.len() > MAX_SOURCE_BYTES || source.contains('\0') {
        return Err(Error::InvalidSource);
    }
    Ok(())
}

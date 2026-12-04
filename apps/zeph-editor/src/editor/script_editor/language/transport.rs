use std::{
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use url::Url;

use super::protocol::TOKEN_TYPES;

mod luau_uri;
mod rust;
#[cfg(test)]
mod tests;
pub(super) use rust::rust_available;

const RESPONSE_TIMEOUT: Duration = Duration::from_secs(8);
const HOVER_TIMEOUT: Duration = Duration::from_secs(2);
const RUST_WORKSPACE_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_MESSAGE_BYTES: usize = 4 * 1024 * 1024;

pub(super) fn find_executable() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("ZEPH_LUAU_LSP") {
        let path = PathBuf::from(path);
        ensure!(
            path.is_absolute() && path.is_file(),
            "ZEPH_LUAU_LSP must point to a Luau language server executable"
        );
        return Ok(path);
    }
    if let Some(bundled) = bundled_executable() {
        return Ok(bundled);
    }
    std::env::var_os("PATH")
        .and_then(|path| {
            std::env::split_paths(&path)
                .filter(|dir| dir.is_absolute())
                .map(|dir| dir.join(executable_name()))
                .find(|path| path.is_file())
        })
        .context("Install luau-lsp on PATH or set ZEPH_LUAU_LSP to its executable")
}

pub(super) fn bundled_executable() -> Option<PathBuf> {
    let executable = std::env::current_exe().ok()?;
    let candidate = executable
        .parent()?
        .join("luau-tools")
        .join(executable_name());
    candidate.is_file().then_some(candidate)
}

fn executable_name() -> &'static str {
    if cfg!(windows) {
        "luau-lsp.exe"
    } else {
        "luau-lsp"
    }
}

pub(super) struct Server {
    child: Child,
    input: ChildStdin,
    messages: mpsc::Receiver<Result<Value>>,
    reader: Option<thread::JoinHandle<()>>,
    configuration: Value,
    language: LanguageId,
    _resources: tempfile::TempDir,
    cancelled: Arc<AtomicBool>,
    request_id: u64,
    pub(super) legend: Vec<String>,
    pub(super) diagnostic_provider: bool,
    pub(super) definition_provider: bool,
    #[cfg(feature = "luau")]
    pub(super) document_symbol_provider: bool,
    pub(super) rename_provider: bool,
    pub(super) hover_provider: bool,
}

#[derive(Clone, Copy)]
enum LanguageId {
    Luau,
    Rust,
}

impl LanguageId {
    fn name(self) -> &'static str {
        match self {
            Self::Luau => "Luau",
            Self::Rust => "Rust",
        }
    }

    fn configuration_section(self) -> &'static str {
        match self {
            Self::Luau => "luau-lsp",
            Self::Rust => "rust-analyzer",
        }
    }
}

impl Server {
    pub(super) fn document_language(&self) -> &'static str {
        match self.language {
            LanguageId::Luau => "luau",
            LanguageId::Rust => "rust",
        }
    }

    pub(super) fn start(
        executable: &Path,
        root: &Path,
        cancelled: Arc<AtomicBool>,
    ) -> Result<Self> {
        Self::start_luau(executable, root, cancelled, false)
    }

    #[cfg(feature = "luau")]
    pub(super) fn start_read_only_checks(
        executable: &Path,
        root: &Path,
        cancelled: Arc<AtomicBool>,
    ) -> Result<Self> {
        Self::start_luau(executable, root, cancelled, true)
    }

    fn start_luau(
        executable: &Path,
        root: &Path,
        cancelled: Arc<AtomicBool>,
        read_only_checks: bool,
    ) -> Result<Self> {
        let resources = tempfile::tempdir()?;
        let settings_path = resources.path().join("settings.json");
        #[cfg(feature = "luau")]
        let disabled_globals = zeph_luau::authoring::disabled_standard_globals()
            .context("Read the Zeph3D Luau sandbox API")?;
        #[cfg(not(feature = "luau"))]
        let disabled_globals: Vec<String> = Vec::new();
        let configuration = json!({
            "platform": {"type": "standard"},
            "sourcemap": {"enabled": false},
            "index": {"enabled": !read_only_checks},
            "types": {"disabledGlobals": disabled_globals},
        });
        std::fs::write(
            &settings_path,
            serde_json::to_vec(&json!({
                "luau-lsp.platform.type": configuration["platform"]["type"],
                "luau-lsp.sourcemap.enabled": configuration["sourcemap"]["enabled"],
                "luau-lsp.index.enabled": configuration["index"]["enabled"],
                "luau-lsp.types.disabledGlobals": configuration["types"]["disabledGlobals"],
            }))?,
        )?;
        let mut command = Command::new(executable);
        command
            .args(["lsp", "--stdio", "--settings"])
            .arg(settings_path)
            .current_dir(root);
        if read_only_checks {
            command.args(["--flag", "LuauSolverV2=true"]);
        }
        #[cfg(feature = "luau")]
        {
            let path = resources.path().join("zeph-entity.d.luau");
            let fields = zeph_render::components::documented_script_fields();
            let definitions = if read_only_checks {
                zeph_luau::authoring::entity_definitions_with_read_only_fields(fields)
            } else {
                zeph_luau::authoring::entity_definitions_with_fields(fields)
            };
            std::fs::write(&path, definitions)?;
            let mut assignment = std::ffi::OsString::from("@zeph3d=");
            assignment.push(path);
            command.arg("--definitions").arg(assignment);
        }
        Self::launch(
            command,
            root,
            LanguageId::Luau,
            configuration,
            resources,
            cancelled,
        )
    }

    fn launch(
        mut command: Command,
        root: &Path,
        language: LanguageId,
        configuration: Value,
        resources: tempfile::TempDir,
        cancelled: Arc<AtomicBool>,
    ) -> Result<Self> {
        let root_uri = Url::from_directory_path(root)
            .map_err(|_| anyhow::anyhow!("Cannot address the project directory"))?;
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let name = language.name();
        let mut child = command
            .spawn()
            .with_context(|| format!("Start {name} language server"))?;
        let input = child.stdin.take().expect("piped stdin");
        let output = child.stdout.take().expect("piped stdout");
        let (send, messages) = mpsc::sync_channel(32);
        let mut server = Self {
            child,
            input,
            messages,
            reader: None,
            configuration,
            language,
            _resources: resources,
            cancelled,
            request_id: 0,
            legend: Vec::new(),
            diagnostic_provider: false,
            definition_provider: false,
            #[cfg(feature = "luau")]
            document_symbol_provider: false,
            rename_provider: false,
            hover_provider: false,
        };
        server.reader = Some(
            thread::Builder::new()
                .name("script-server-stdout".into())
                .spawn(move || {
                    let mut reader = BufReader::new(output);
                    loop {
                        let result = read_message(&mut reader);
                        let failed = result.is_err();
                        if send.send(result).is_err() || failed {
                            break;
                        }
                    }
                })?,
        );
        let initialization =
            matches!(language, LanguageId::Rust).then(|| server.configuration.clone());
        let result = server.request(
            "initialize",
            json!({
                "processId": std::process::id(),
                "rootUri": root_uri.as_str(),
                "workspaceFolders": [{"uri": root_uri.as_str(), "name": "Zeph3D project"}],
                "initializationOptions": initialization,
                "capabilities": {
                    "experimental": {"serverStatusNotification": matches!(language, LanguageId::Rust)},
                    "general": {"positionEncodings": ["utf-16"]},
                    "workspace": {
                        "configuration": true,
                        "workspaceEdit": {"documentChanges": true}
                    },
                    "textDocument": {
                        "completion": {"completionItem": {"snippetSupport": false}},
                        "definition": {"linkSupport": true},
                        "documentSymbol": {"hierarchicalDocumentSymbolSupport": true},
                        "hover": {"contentFormat": ["markdown", "plaintext"]},
                        "rename": {"prepareSupport": false},
                        "diagnostic": {"relatedDocumentSupport": false},
                        "semanticTokens": {
                            "requests": {"full": true}, "formats": ["relative"],
                            "tokenTypes": TOKEN_TYPES, "tokenModifiers": []
                        }
                    }
                }
            }),
        )?;
        let capabilities = &result["capabilities"];
        ensure!(
            capabilities["positionEncoding"]
                .as_str()
                .unwrap_or("utf-16")
                == "utf-16",
            "{name} language server did not negotiate UTF-16 positions"
        );
        ensure!(
            capabilities["completionProvider"].is_object(),
            "{name} language server has no completion provider"
        );
        server.legend = serde_json::from_value(
            capabilities["semanticTokensProvider"]["legend"]["tokenTypes"].clone(),
        )
        .unwrap_or_default();
        server.diagnostic_provider = capabilities["diagnosticProvider"].is_object();
        let definition = &capabilities["definitionProvider"];
        server.definition_provider = definition == true || definition.is_object();
        #[cfg(feature = "luau")]
        {
            let symbols = &capabilities["documentSymbolProvider"];
            server.document_symbol_provider = symbols == true || symbols.is_object();
        }
        let rename = &capabilities["renameProvider"];
        server.rename_provider = rename == true || rename.is_object();
        let hover = &capabilities["hoverProvider"];
        server.hover_provider = hover == true || hover.is_object();
        server.notify("initialized", json!({}))?;
        if matches!(language, LanguageId::Rust) {
            server.wait_for_rust_workspace()?;
        }
        Ok(server)
    }

    fn send(&mut self, mut message: Value) -> Result<()> {
        if cfg!(windows) && matches!(self.language, LanguageId::Luau) {
            luau_uri::normalize_message(&mut message);
        }
        let body = serde_json::to_vec(&message)?;
        write!(self.input, "Content-Length: {}\r\n\r\n", body.len())?;
        self.input.write_all(&body)?;
        self.input.flush()?;
        Ok(())
    }

    pub(super) fn notify(&mut self, method: &str, params: Value) -> Result<()> {
        self.send(json!({"jsonrpc": "2.0", "method": method, "params": params}))
    }

    pub(super) fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        self.request_until(method, params, RESPONSE_TIMEOUT, None)
    }

    pub(super) fn request_hover(&mut self, params: Value, cancelled: &AtomicBool) -> Result<Value> {
        self.request_until("textDocument/hover", params, HOVER_TIMEOUT, Some(cancelled))
    }

    fn request_until(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
        cancelled: Option<&AtomicBool>,
    ) -> Result<Value> {
        let deadline = Instant::now() + timeout;
        for _ in 0..3 {
            if cancelled.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                return Ok(Value::Null);
            }
            self.request_id += 1;
            let id = self.request_id;
            self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
            loop {
                let Some(message) = self.receive(method, deadline, cancelled)? else {
                    self.notify("$/cancelRequest", json!({"id": id}))?;
                    return Ok(Value::Null);
                };
                if message["id"].as_u64() != Some(id) {
                    continue;
                }
                let error = &message["error"];
                if matches!(self.language, LanguageId::Rust)
                    && matches!(error["code"].as_i64(), Some(-32801 | -32802))
                {
                    break;
                }
                if error.is_null() {
                    return Ok(message.get("result").cloned().unwrap_or(Value::Null));
                }
                if cancelled.is_some() {
                    return Ok(Value::Null);
                }
                bail!(
                    "{} language server {method}: {}",
                    self.language.name(),
                    error["message"]
                );
            }
        }
        Ok(Value::Null)
    }

    fn receive(
        &mut self,
        method: &str,
        deadline: Instant,
        cancelled: Option<&AtomicBool>,
    ) -> Result<Option<Value>> {
        let name = self.language.name();
        loop {
            ensure!(
                !self.cancelled.load(Ordering::Relaxed),
                "{name} language server stopped"
            );
            let expired = Instant::now() >= deadline;
            if cancelled.is_some_and(|flag| flag.load(Ordering::Relaxed) || expired) {
                return Ok(None);
            }
            ensure!(!expired, "{name} language server timed out during {method}");
            let message = match self.messages.recv_timeout(Duration::from_millis(50)) {
                Ok(message) => message?,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(error) => return Err(error).context("Read language server response"),
            };
            if let Some(method) = message["method"].as_str()
                && !message["id"].is_null()
            {
                self.answer(method, &message)?;
                continue;
            }
            return Ok(Some(message));
        }
    }

    fn wait_for_rust_workspace(&mut self) -> Result<()> {
        let deadline = Instant::now() + RUST_WORKSPACE_TIMEOUT;
        loop {
            let message = self
                .receive("indexing", deadline, None)?
                .context("Rust indexing cancelled")?;
            if message["method"] == "experimental/serverStatus"
                && message["params"]["quiescent"] == true
            {
                ensure!(
                    message["params"]["health"] != "error",
                    "Failed to index the Rust crate: {}",
                    message["params"]["message"]
                        .as_str()
                        .unwrap_or("unknown error")
                );
                return Ok(());
            }
        }
    }

    fn answer(&mut self, method: &str, message: &Value) -> Result<()> {
        let id = &message["id"];
        let section = self.language.configuration_section();
        let result = if method == "workspace/configuration" {
            let entries = message["params"]["items"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|item| {
                    if item["section"].as_str() == Some(section) {
                        self.configuration.clone()
                    } else {
                        json!({(section): self.configuration})
                    }
                })
                .collect::<Vec<_>>();
            json!({"jsonrpc": "2.0", "id": id, "result": entries})
        } else if method == "window/workDoneProgress/create" {
            json!({"jsonrpc": "2.0", "id": id, "result": null})
        } else {
            json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "Method not supported"}})
        };
        self.send(result)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        // Dropping the receiver lets the stdout reader leave a full queue.
        let (_, empty) = mpsc::channel();
        drop(std::mem::replace(&mut self.messages, empty));
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn read_message(reader: &mut impl BufRead) -> Result<Value> {
    let mut length = None;
    for _ in 0..8 {
        let mut line = Vec::new();
        let count = (&mut *reader).take(1025).read_until(b'\n', &mut line)?;
        ensure!(count > 0, "Language server closed stdout");
        ensure!(count <= 1024 && line.ends_with(b"\n"), "Invalid LSP header");
        if line == b"\r\n" {
            let length = length.context("Missing LSP Content-Length")?;
            let mut bytes = vec![0; length];
            reader.read_exact(&mut bytes)?;
            return serde_json::from_slice(&bytes).context("Decode language server message");
        }
        let line = std::str::from_utf8(&line)?;
        if let Some((key, value)) = line.split_once(':')
            && key.eq_ignore_ascii_case("Content-Length")
        {
            let size: usize = value.trim().parse()?;
            ensure!(
                length.is_none() && size <= MAX_MESSAGE_BYTES,
                "Invalid LSP Content-Length"
            );
            length = Some(size);
        }
    }
    bail!("Too many LSP headers")
}

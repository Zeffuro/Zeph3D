const byId = (id) => document.getElementById(id);
const canvas = byId("game");
const status = byId("status");
const play = byId("play");
const restart = byId("restart");
const capture = byId("capture");
const sound = byId("sound");

const files = ["geometry.bin", "guest.wasm", "index.html", "player.css", "player.js",
    "renderer.js", "renderer_bg.wasm", "scene.json", "texture.rgba"];
const required = ["geometry.bin", "guest.wasm", "renderer.js", "renderer_bg.wasm", "scene.json", "texture.rgba"];
const buttons = new Map(Object.entries({KeyW: 1, ArrowUp: 1, KeyS: 2, ArrowDown: 2,
    KeyA: 4, ArrowLeft: 4, KeyD: 8, ArrowRight: 8}));
const held = new Set();
const tick = 1000 / 60;
const maxFinishes = 1_000_000;
const storageKey = "zeph.signal-crossing.v1";
const report = {
    state: "loading", gpu: [], contentId: null, documentReadyMs: null, firstInputMs: null, firstInputLatencyMs: null,
    position: null, frames: 0, intervals: [], skippedFrames: 0, finishes: 0,
    storage: "unread", audio: "inactive", soundsPlayed: 0, pointerLocked: false, error: null,
};
Object.defineProperty(window, "zephProbe", {get: () => structuredClone(report)});

let guest;
let renderer;
let yaw = 0;
let pitch = 0;
let dragged = null;
let playing = false;
let audio;
let firstKeyMs = null;
let movementPending = false;

function show(message, state) {
    status.textContent = message;
    report.state = state;
}

function fail(error) {
    report.error = error instanceof Error ? error.message : String(error);
    const reason = report.gpu.at(-1)?.reason;
    const message = reason === "adapter_unavailable" ? "No WebGPU adapter is available in this browser session." : report.error;
    show(message, "blocked");
    playing = false;
    play.hidden = restart.hidden = capture.hidden = sound.hidden = true;
    byId("instructions").hidden = true;
}

async function sha256(bytes) {
    const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
    return Array.from(digest, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

async function readPackage() {
    if (!isSecureContext) throw new Error("This player requires HTTPS or localhost.");
    const fetched = await fetch("manifest.json", {cache: "no-store"});
    if (!fetched.ok) throw new Error(`Package manifest could not be opened (${fetched.status}).`);
    const manifest = await fetched.json();
    const isHash = (value) => typeof value === "string" && /^[a-f0-9]{64}$/.test(value);
    if (manifest.version !== 1 || !isHash(manifest.id) || !Array.isArray(manifest.files)
        || manifest.files.length !== files.length || !manifest.files.every((record, i) =>
            Array.isArray(record) && record.length === 3 && record[0] === files[i] && isHash(record[1])
            && Number.isSafeInteger(record[2]) && record[2] > 0 && record[2] <= 16_777_216)) {
        throw new Error("The browser package manifest is invalid.");
    }
    const canonical = new TextEncoder().encode(JSON.stringify(manifest.files));
    if (await sha256(canonical) !== manifest.id) throw new Error("The package version does not match its manifest.");
    report.contentId = manifest.id;
    const payloads = await Promise.all(manifest.files.filter(([name]) => required.includes(name))
        .map(async ([name, digest, bytes]) => {
            const response = await fetch(`${name}?v=${manifest.id}`);
            if (!response.ok) throw new Error(`Could not load ${name} (${response.status}).`);
            if (name.endsWith(".wasm") && response.headers.get("Content-Type")?.split(";")[0] !== "application/wasm") {
                throw new Error(`The server must send ${name} as application/wasm.`);
            }
            const data = await response.arrayBuffer();
            if (data.byteLength !== bytes || await sha256(data) !== digest) throw new Error(`Content changed for ${name}.`);
            return [name, data];
        }));
    return Object.fromEntries(payloads);
}

async function openRuntime(payload) {
    const source = new Blob([payload["renderer.js"]], {type: "text/javascript"});
    const script = URL.createObjectURL(source);
    try {
        const bindings = await import(script);
        await bindings.default({module_or_path: payload["renderer_bg.wasm"]});
        const scene = JSON.parse(new TextDecoder().decode(payload["scene.json"]));
        if (scene.version !== 1 || typeof scene.title !== "string") throw new Error("Invalid browser scene.");
        const module = await WebAssembly.compile(payload["guest.wasm"]);
        if (WebAssembly.Module.imports(module).length) throw new Error("The gameplay guest must have no host imports.");
        guest = (await WebAssembly.instantiate(module)).exports;
        if (!guest.setup(...scene.spawn, ...scene.bounds, ...scene.goal)) throw new Error("Invalid scene bounds or goal.");
        const geometry = new DataView(payload["geometry.bin"]);
        if (geometry.byteLength % 4) throw new Error("Invalid scene geometry.");
        const vertices = new Float32Array(geometry.byteLength / 4);
        for (let i = 0; i < vertices.length; i++) vertices[i] = geometry.getFloat32(i * 4, true);
        renderer = await bindings.open_renderer(canvas, vertices, new Uint8Array(payload["texture.rgba"]),
            ...scene.texture_size, (details) => report.gpu.push(JSON.parse(details)));
        byId("title").textContent = scene.title;
        document.title = `${scene.title} | Zeph3D`;
        report.wasmGuestBytes = payload["guest.wasm"].byteLength;
        report.wasmRendererBytes = payload["renderer_bg.wasm"].byteLength;
    } finally {
        URL.revokeObjectURL(script);
    }
}

function readFinishes() {
    try {
        const stored = JSON.parse(localStorage.getItem(storageKey));
        const value = stored?.finishes;
        if (stored?.version === 1 && Number.isInteger(value) && value >= 0 && value <= maxFinishes) report.finishes = value;
        report.storage = "available";
    } catch {
        report.storage = "session-only";
    }
    showFinishes();
}

function showFinishes() {
    const count = byId("finishes");
    count.textContent = `Finishes ${report.finishes}`;
    count.hidden = false;
}

function unlockAudio() {
    if (!window.AudioContext) {
        report.audio = "unsupported";
        return;
    }
    try {
        audio ??= new AudioContext();
        if (audio.state !== "running") {
            report.audio = "waiting";
            sound.hidden = false;
        }
        audio.resume().then(() => {
            report.audio = "ready";
            sound.hidden = true;
        }, () => {
            report.audio = "blocked";
            sound.hidden = false;
        });
    } catch {
        report.audio = "blocked";
        sound.hidden = false;
    }
}

function cue() {
    if (audio?.state !== "running") return;
    const now = audio.currentTime;
    const tone = audio.createOscillator();
    const volume = audio.createGain();
    tone.frequency.setValueAtTime(660, now);
    tone.frequency.setValueAtTime(880, now + 0.075);
    volume.gain.setValueAtTime(0.07, now);
    volume.gain.exponentialRampToValueAtTime(0.001, now + 0.25);
    tone.connect(volume).connect(audio.destination);
    tone.onended = () => { tone.disconnect(); volume.disconnect(); };
    tone.start(now);
    tone.stop(now + 0.26);
    report.soundsPlayed++;
}

function lockState() {
    const locked = document.pointerLockElement === canvas;
    if (report.pointerLocked && !locked) held.clear();
    report.pointerLocked = locked;
    capture.textContent = locked ? "Release pointer" : "Capture pointer";
    capture.setAttribute("aria-pressed", String(locked));
}

function releasePointer() {
    dragged = null;
    if (document.pointerLockElement === canvas) document.exitPointerLock();
}

function start() {
    guest.restart();
    held.clear();
    yaw = pitch = 0;
    playing = true;
    show("Reach the signal gate", "playing");
    play.hidden = restart.hidden = true;
    capture.hidden = !canvas.requestPointerLock;
    canvas.focus();
    unlockAudio();
}

function complete() {
    playing = false;
    held.clear();
    releasePointer();
    report.finishes = Math.min(maxFinishes, report.finishes + 1);
    try {
        localStorage.setItem(storageKey, JSON.stringify({version: 1, finishes: report.finishes}));
        report.storage = "saved";
    } catch {
        report.storage = "session-only";
    }
    showFinishes();
    cue();
    show("Signal reached", "finished");
    capture.hidden = true;
    restart.hidden = false;
    restart.focus();
}

play.addEventListener("click", start);
restart.addEventListener("click", start);
sound.addEventListener("click", unlockAudio);
capture.addEventListener("click", () => {
    if (document.pointerLockElement === canvas) return releasePointer();
    const refused = () => show("Pointer capture is unavailable. Drag to look.", "playing");
    try {
        canvas.focus();
        canvas.requestPointerLock()?.catch(refused);
    } catch { refused(); }
});
document.addEventListener("pointerlockchange", lockState);
document.addEventListener("pointerlockerror", () => {
    if (playing) show("Pointer capture is unavailable. Drag to look.", "playing");
});
canvas.addEventListener("pointerdown", (event) => {
    if (!playing || event.button !== 0 || document.pointerLockElement === canvas) return;
    canvas.focus();
    dragged = event.pointerId;
    canvas.setPointerCapture(event.pointerId);
});
canvas.addEventListener("lostpointercapture", () => { dragged = null; });
document.addEventListener("pointermove", (event) => {
    if (!playing || !(document.pointerLockElement === canvas || dragged === event.pointerId)) return;
    yaw = (yaw + event.movementX * 0.003) % (2 * Math.PI);
    pitch = Math.min(1.25, Math.max(-1.25, pitch - event.movementY * 0.003));
});
window.addEventListener("blur", () => { held.clear(); releasePointer(); });
document.addEventListener("visibilitychange", () => { if (document.hidden) held.clear(); });
window.addEventListener("keydown", (event) => {
    if (event.code === "Escape" && document.pointerLockElement === canvas) {
        releasePointer();
        return;
    }
    if (!playing || !buttons.has(event.code) || event.altKey || event.ctrlKey || event.metaKey) return;
    event.preventDefault();
    firstKeyMs ??= performance.now();
    held.add(event.code);
});
window.addEventListener("keyup", (event) => { held.delete(event.code); });

function runFrames() {
    let previous;
    let debt = 0;
    function frame(now) {
        if (report.error) return;
        try {
            const elapsed = previous === undefined ? 0 : now - previous;
            previous = now;
            if (playing && !document.hidden) {
                let keys = 0;
                for (const key of held) keys |= buttons.get(key);
                debt += Math.min(elapsed, 100);
                while (playing && debt >= tick) {
                    debt -= tick;
                    if (guest.step(keys, yaw)) complete();
                    movementPending ||= keys !== 0 && report.firstInputMs === null;
                }
            } else {
                debt = 0;
            }
            const position = [guest.position_x(), guest.position_z()];
            if (renderer.draw(...position, yaw, pitch)) {
                report.frames++;
                if (movementPending && report.position?.some((value, i) => value !== position[i])) {
                    const inputNow = performance.now();
                    report.firstInputMs = inputNow;
                    report.firstInputLatencyMs = inputNow - firstKeyMs;
                    movementPending = false;
                }
                report.position = position;
                if (report.documentReadyMs === null) {
                    report.documentReadyMs = performance.now();
                    play.hidden = false;
                    show("Ready to play", "ready");
                }
                if (elapsed > 0 && !document.hidden && report.intervals.length < 400) report.intervals.push(elapsed);
            } else {
                report.skippedFrames++;
            }
            requestAnimationFrame(frame);
        } catch (error) { fail(error); }
    }
    requestAnimationFrame(frame);
}

try {
    report.secureContext = isSecureContext;
    report.crossOriginIsolated = crossOriginIsolated;
    const payload = await readPackage();
    await openRuntime(payload);
    readFinishes();
    runFrames();
} catch (error) { fail(error); }

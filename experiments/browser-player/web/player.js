const byId = (id) => document.getElementById(id);
const canvas = byId("game");
const status = byId("status");
const play = byId("play");
const restart = byId("restart");
const restore = byId("restore");
const capture = byId("capture");
const sound = byId("sound");

const files = ["geometry.bin", "guest.wasm", "index.html", "player.css", "player.js",
    "renderer.js", "renderer_bg.wasm", "scene.json", "texture.rgba"];
const required = ["geometry.bin", "guest.wasm", "renderer.js", "renderer_bg.wasm", "scene.json", "texture.rgba"];
const buttons = new Map(Object.entries({KeyW: 1, ArrowUp: 1, KeyS: 2, ArrowDown: 2,
    KeyA: 4, ArrowLeft: 4, KeyD: 8, ArrowRight: 8}));
const held = new Set();
const tick = 1000 / 60;
const playingPrompt = "Reach the signal gate";
const maxFinishes = 1_000_000;
const storageKey = "zeph.signal-crossing.v1";
const report = {
    state: "loading", gpu: [], contentId: null, documentReadyMs: null, firstInputMs: null, firstInputLatencyMs: null,
    position: null, frames: 0, intervals: [], skippedFrames: 0, finishes: 0,
    activeIntervals: {count: 0, longestMs: 0, budgetMs: 16.7, overBudget: 0},
    storage: "unread", audio: "inactive", soundsPlayed: 0, pointerLocked: false, error: null,
};
Object.defineProperty(window, "zephProbe", {get: () => structuredClone(report)});

let guest;
let renderer;
let graphics;
let graphicsAttempt = 0;
let restoreFrom = null;
let yaw = 0;
let pitch = 0;
let dragged = null;
let lockRequest = null;
let playing = false;
let audio;
let audioAttempt = 0;
let pendingCue = false;
let firstKeyMs = null;
let movementPending = false;
let framePending = null;
let previousFrame;
let debt = 0;
let savedFinishes = 0;
let pendingFinishes = 0;

function show(message, state) {
    status.textContent = message;
    report.state = state;
}

function fail(error) {
    if (report.error !== null) return;
    report.error = error instanceof Error ? error.message : String(error);
    const reason = report.gpu.at(-1)?.reason;
    let message = report.error;
    if (reason === "adapter_unavailable") message = "No WebGPU adapter is available in this browser session.";
    if (restoreFrom !== null) {
        message = "Graphics could not restart. Your progress is still here. Try again.";
    } else if (reason === "device_lost" && renderer) {
        restoreFrom = report.state;
        message = "Graphics connection lost. Restore graphics to continue.";
    } else if (reason === "device_lost") {
        message = "The game lost its graphics device. Reload the page to try again.";
    }
    show(message, "blocked");
    if (framePending !== null) cancelAnimationFrame(framePending);
    framePending = null;
    playing = false;
    if (restoreFrom === null) pendingCue = false;
    audioAttempt++;
    releaseInput();
    play.hidden = restart.hidden = capture.hidden = sound.hidden = true;
    byId("instructions").hidden = true;
    restore.hidden = restoreFrom === null;
    if (!restore.hidden) restore.focus();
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
        graphics = {open: bindings.open_renderer, vertices, texture: new Uint8Array(payload["texture.rgba"]),
            size: scene.texture_size};
        await openGraphics();
        byId("title").textContent = scene.title;
        document.title = `${scene.title} | Zeph3D`;
        report.wasmGuestBytes = payload["guest.wasm"].byteLength;
        report.wasmRendererBytes = payload["renderer_bg.wasm"].byteLength;
    } finally {
        URL.revokeObjectURL(script);
    }
}

async function openGraphics() {
    const attempt = ++graphicsAttempt;
    report.gpu = [];
    const previous = renderer;
    renderer = null;
    previous?.free();
    const {open, vertices, texture, size} = graphics;
    renderer = await open(canvas, vertices, texture, ...size, details => {
        // A retired device can still deliver a loss notification.
        if (attempt !== graphicsAttempt || report.error !== null) return;
        const event = JSON.parse(details);
        report.gpu.push(event);
        if (event.stage === "blocked") fail(event.message);
    });
}

restore.addEventListener("click", async () => {
    if (restoreFrom === null || report.state !== "blocked" || restore.disabled) return;
    restore.disabled = restore.hidden = true;
    report.error = null;
    show("Restoring graphics…", "restoring");
    try {
        await openGraphics();
        resumeFrames();
    } catch (error) {
        fail(error);
    } finally {
        restore.disabled = false;
        if (!restore.hidden) restore.focus();
    }
});

function finishRestore() {
    const state = restoreFrom;
    restoreFrom = null;
    byId("instructions").hidden = false;
    if (state === "playing") {
        playing = true;
        show(playingPrompt, "playing");
        capture.hidden = !canvas.requestPointerLock;
        canvas.focus();
        unlockAudio();
    } else if (state === "finishing" || state === "finished") {
        report.state = "finishing";
        if (report.audio === "blocked") sound.hidden = false;
        else if (audio) syncAudio();
    } else {
        show("Ready to play", "ready");
        play.hidden = false;
        play.focus();
    }
}

function storedCount() {
    const raw = localStorage.getItem(storageKey);
    if (raw === null) return 0;
    const stored = JSON.parse(raw);
    const value = stored?.finishes;
    if (stored?.version !== 1 || !Number.isInteger(value) || value < 0 || value > maxFinishes) {
        throw new Error("Unrecognized finish record");
    }
    return value;
}

function readFinishes() {
    if (report.storage === "saving") return;
    try {
        const latest = storedCount();
        if (latest !== savedFinishes || report.storage !== "saved") {
            report.storage = pendingFinishes ? "session-only" : "available";
        }
        savedFinishes = latest;
    } catch {
        report.storage = "session-only";
    }
    showFinishes();
}

function commitFinishes() {
    try {
        // Merge only this tab's unsaved finishes with the latest shared total.
        savedFinishes = storedCount();
        const finishes = Math.min(maxFinishes, savedFinishes + pendingFinishes);
        localStorage.setItem(storageKey, JSON.stringify({version: 1, finishes}));
        savedFinishes = finishes;
        pendingFinishes = 0;
        report.storage = "saved";
    } catch {
        report.storage = "session-only";
    }
    showFinishes();
}

async function saveFinish() {
    pendingFinishes = Math.min(maxFinishes, pendingFinishes + 1);
    if (report.storage === "saving") {
        showFinishes();
        return;
    }
    try {
        if (navigator.locks) {
            report.storage = "saving";
            showFinishes();
            await navigator.locks.request(storageKey, commitFinishes);
        } else {
            commitFinishes();
        }
    } catch {
        report.storage = "session-only";
        showFinishes();
    }
}

function showFinishes() {
    const count = byId("finishes");
    report.finishes = Math.min(maxFinishes, savedFinishes + pendingFinishes);
    const storageNote = report.storage === "session-only" ? " (this session only)"
        : report.storage === "saving" ? " (saving)" : "";
    count.textContent = `Finishes ${report.finishes}${storageNote}`;
    count.hidden = false;
}

function setAudioState(state) {
    report.audio = state;
    sound.hidden = state !== "waiting" && state !== "blocked";
}

function syncAudio() {
    if (report.error !== null || restoreFrom !== null || report.audio === "blocked") return;
    if (audio.state !== "running") {
        setAudioState("waiting");
        return;
    }
    setAudioState("ready");
    if (!pendingCue) return;
    try {
        cue();
    } catch {
        setAudioState("blocked");
    }
}

async function unlockAudio() {
    if (!window.AudioContext) {
        setAudioState("unsupported");
        return;
    }
    const attempt = ++audioAttempt;
    try {
        if (!audio || audio.state === "closed") {
            const context = new AudioContext();
            audio = context;
            context.addEventListener("statechange", () => {
                if (context === audio) syncAudio();
            });
        }
        if (audio.state !== "running" || report.audio !== "ready") setAudioState("waiting");
        await audio.resume();
        if (attempt === audioAttempt) syncAudio();
    } catch {
        if (attempt === audioAttempt) setAudioState("blocked");
    }
}

function cue() {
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
    pendingCue = false;
    report.soundsPlayed++;
    tone.stop(now + 0.26);
}

function lockState() {
    const locked = document.pointerLockElement === canvas;
    if (locked && !lockRequest?.active) {
        document.exitPointerLock();
        return;
    }
    if (locked) {
        show(playingPrompt, "playing");
    } else {
        lockRequest = null;
        if (report.pointerLocked) held.clear();
    }
    report.pointerLocked = locked;
    capture.textContent = locked ? "Release pointer" : "Capture pointer";
    capture.setAttribute("aria-pressed", String(locked));
}

function releaseInput() {
    held.clear();
    if (lockRequest) lockRequest.active = false;
    if (dragged !== null && canvas.hasPointerCapture(dragged)) canvas.releasePointerCapture(dragged);
    dragged = null;
    if (document.pointerLockElement === canvas) document.exitPointerLock();
}

function start() {
    if (report.state !== "ready" && report.state !== "finished") return;
    guest.restart();
    pendingCue = false;
    releaseInput();
    yaw = pitch = 0;
    playing = true;
    show(playingPrompt, "playing");
    play.hidden = restart.hidden = true;
    capture.hidden = !canvas.requestPointerLock;
    canvas.focus();
    resumeFrames();
    unlockAudio();
}

function complete() {
    playing = false;
    report.state = "finishing";
    releaseInput();
    capture.hidden = true;
    saveFinish();
    pendingCue = report.audio !== "unsupported";
    if (audio) syncAudio();
}

function lockRefused(request) {
    if (lockRequest !== request) return;
    lockRequest = null;
    if (request.active) show("Pointer capture is unavailable. Drag to look.", "playing");
}

play.addEventListener("click", start);
restart.addEventListener("click", start);
sound.addEventListener("click", unlockAudio);
capture.addEventListener("click", () => {
    if (!playing || document.hidden) return;
    if (document.pointerLockElement === canvas) return releaseInput();
    // Older browsers only report the result via events, with no request ID.
    if (lockRequest) return;
    const request = {active: true, legacy: false};
    lockRequest = request;
    try {
        canvas.focus();
        const result = canvas.requestPointerLock();
        if (result) result.catch(() => lockRefused(request));
        else request.legacy = true;
    } catch { lockRefused(request); }
});
document.addEventListener("pointerlockchange", lockState);
document.addEventListener("pointerlockerror", () => {
    if (lockRequest?.legacy) lockRefused(lockRequest);
});
canvas.addEventListener("pointerdown", (event) => {
    if (!playing || dragged !== null || event.button !== 0 || document.pointerLockElement === canvas) return;
    canvas.focus();
    dragged = event.pointerId;
    canvas.setPointerCapture(event.pointerId);
});
canvas.addEventListener("lostpointercapture", (event) => {
    if (dragged === event.pointerId) dragged = null;
});
document.addEventListener("pointermove", (event) => {
    const locked = lockRequest?.active && document.pointerLockElement === canvas;
    if (!playing || !(locked || dragged === event.pointerId)) return;
    yaw = (yaw + event.movementX * 0.003) % (2 * Math.PI);
    pitch = Math.min(1.25, Math.max(-1.25, pitch - event.movementY * 0.003));
});
window.addEventListener("blur", releaseInput);
document.addEventListener("visibilitychange", () => {
    if (document.hidden) releaseInput();
    else resumeFrames();
});
window.addEventListener("keydown", (event) => {
    if (event.code === "Escape") {
        releaseInput();
        return;
    }
    if (!playing || !buttons.has(event.code) || event.altKey || event.ctrlKey || event.metaKey) return;
    event.preventDefault();
    firstKeyMs ??= performance.now();
    held.add(event.code);
});
window.addEventListener("keyup", (event) => { held.delete(event.code); });

function resumeFrames() {
    previousFrame = undefined;
    debt = 0;
    // A lost surface can stall animation callbacks until a new image is submitted.
    if (report.state === "restoring" && renderer && !document.hidden && framePending === null) {
        frame(performance.now());
        return;
    }
    requestFrame();
}

function requestFrame() {
    if (framePending !== null || !renderer || document.hidden || report.error !== null) return;
    framePending = requestAnimationFrame(frame);
}

function frame(now) {
    framePending = null;
    if (document.hidden || report.error !== null) return;
    try {
        if (playing) {
            const elapsed = previousFrame === undefined ? 0 : now - previousFrame;
            previousFrame = now;
            if (elapsed > 0) {
                if (report.intervals.length < 400) report.intervals.push(elapsed);
                const timing = report.activeIntervals;
                timing.count++;
                timing.longestMs = Math.max(timing.longestMs, elapsed);
                if (elapsed > timing.budgetMs) timing.overBudget++;
            }
            let keys = 0;
            for (const key of held) keys |= buttons.get(key);
            debt += Math.min(elapsed, 100);
            while (playing && debt >= tick) {
                debt -= tick;
                if (guest.step(keys, yaw)) complete();
                movementPending ||= keys !== 0 && report.firstInputMs === null;
            }
        }
        const position = [guest.position_x(), guest.position_z()];
        if (!renderer.draw(...position, yaw, pitch)) {
            // The first or final image still needs to reach the surface before we can idle.
            report.skippedFrames++;
            requestFrame();
            return;
        }
        report.frames++;
        if (movementPending && report.position?.some((value, i) => value !== position[i])) {
            const inputNow = performance.now();
            report.firstInputMs = inputNow;
            report.firstInputLatencyMs = inputNow - firstKeyMs;
            movementPending = false;
        }
        report.position = position;
        if (restoreFrom !== null) finishRestore();
        if (report.documentReadyMs === null) {
            report.documentReadyMs = performance.now();
            play.hidden = false;
            show("Ready to play", "ready");
        } else if (report.state === "finishing") {
            show("Signal reached", "finished");
            restart.hidden = false;
            restart.focus();
        }
        if (playing) requestFrame();
    } catch (error) { fail(error); }
}

try {
    report.secureContext = isSecureContext;
    report.crossOriginIsolated = crossOriginIsolated;
    const payload = await readPackage();
    await openRuntime(payload);
    readFinishes();
    window.addEventListener("storage", event => {
        if (event.key === storageKey || event.key === null) readFinishes();
    });
    window.addEventListener("pageshow", event => {
        if (event.persisted) readFinishes();
    });
    requestFrame();
} catch (error) { fail(error); }

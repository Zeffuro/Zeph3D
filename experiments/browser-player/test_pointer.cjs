const assert = require("node:assert/strict");

function watchDevice() {
    const request = GPUAdapter.prototype.requestDevice;
    GPUAdapter.prototype.requestDevice = async function (...args) {
        const device = await request.apply(this, args);
        window.loseDevice = async () => {
            const lost = device.lost;
            device.destroy();
            return (await lost).reason;
        };
        return device;
    };
    document.addEventListener("pointerdown", event => { window.pointerId = event.pointerId; });
}

async function snapshot(page) {
    return page.evaluate(async () => {
        await new Promise(resolve => setTimeout(resolve, 120));
        const {state, frames, error, pointerLocked, finishes} = window.zephProbe;
        const game = document.querySelector("#game");
        return {
            state, frames, error, pointerLocked, finishes,
            status: document.querySelector("#status").textContent,
            pressed: document.querySelector("#capture").getAttribute("aria-pressed"),
            locked: document.pointerLockElement === game,
            dragging: window.pointerId !== undefined && game.hasPointerCapture(window.pointerId),
            hidden: ["play", "restart", "capture", "sound", "instructions"]
                .every(id => document.getElementById(id).hidden),
        };
    });
}

async function play(page, url) {
    await page.goto(url);
    await page.waitForFunction(() => ["ready", "blocked"].includes(window.zephProbe?.state));
    const ready = await snapshot(page);
    assert.equal(ready.state, "ready", ready.status);
    await page.locator("#play").click();
    const playing = await snapshot(page);
    assert.equal(playing.state, "playing");
    return playing;
}

async function capture(page) {
    await page.locator("#capture").click();
    await page.waitForFunction(() => window.zephProbe.pointerLocked);
    const held = await snapshot(page);
    assert.ok(held.locked);
    assert.equal(held.pressed, "true");
    return held;
}

async function loseDevice(page) {
    assert.equal(await page.evaluate(() => window.loseDevice()), "destroyed");
    await page.waitForFunction(() => window.zephProbe.state === "blocked", null, {polling: 50, timeout: 5000});
    const frames = await page.evaluate(() => window.zephProbe.frames);
    const blocked = await snapshot(page);
    assert.match(blocked.error, /WebGPU device was lost/i);
    assert.match(blocked.status, /Restore graphics/);
    assert.ok(await page.locator("#restore").isVisible());
    const event = await page.evaluate(() => window.zephProbe.gpu.at(-1));
    assert.equal(event.reason, "device_lost");
    assert.equal(event.message, blocked.error);
    assert.equal(blocked.frames, frames);
    assert.equal(blocked.locked, false);
    assert.equal(blocked.dragging, false);
    assert.equal(blocked.pointerLocked, false);
    assert.equal(blocked.pressed, "false");
    assert.ok(blocked.hidden);
    return blocked;
}

async function verify(page, url) {
    const errors = [];
    page.on("pageerror", error => errors.push(error.message));
    await page.addInitScript(watchDevice);
    await play(page, url);
    await capture(page);
    await loseDevice(page);

    await play(page, url);
    const box = await page.locator("#game").boundingBox();
    await page.mouse.move(box.x + 80, box.y + 60);
    await page.mouse.down();
    try {
        await page.mouse.move(box.x + 110, box.y + 65);
        assert.ok((await snapshot(page)).dragging);
        await loseDevice(page);
    } finally {
        await page.mouse.up();
    }

    const initial = await play(page, url);
    await page.evaluate(() => {
        const game = document.querySelector("#game");
        game.requestPointerLock = () => Promise.reject(new Error("Capture declined"));
    });
    await page.locator("#capture").click();
    assert.match((await snapshot(page)).status, /Drag to look/);
    await page.evaluate(() => { delete document.querySelector("#game").requestPointerLock; });
    assert.equal((await capture(page)).status, initial.status);
    await page.keyboard.press("Escape");
    await page.waitForFunction(() => !window.zephProbe.pointerLocked && !document.pointerLockElement);

    await play(page, url);
    await page.evaluate(() => {
        document.querySelector("#game").requestPointerLock = () =>
            new Promise((resolve, reject) => { window.refuse = () => reject(new Error("Late refusal")); });
    });
    await page.locator("#capture").click();
    // A lost presentation surface can stop animation callbacks before the next draw.
    await page.evaluate(() => {
        window.originalFrame = window.requestAnimationFrame;
        window.requestAnimationFrame = () => { window.drawStopped = true; return 0; };
    });
    await page.waitForFunction(() => window.drawStopped, null, {polling: 50});
    const lost = await loseDevice(page);
    await page.evaluate(() => window.refuse());
    assert.deepEqual(await snapshot(page), lost);
    await page.evaluate(() => {
        const submit = GPUQueue.prototype.submit;
        GPUQueue.prototype.submit = function (...args) {
            const result = submit.apply(this, args);
            window.requestAnimationFrame = window.originalFrame;
            GPUQueue.prototype.submit = submit;
            return result;
        };
    });
    await page.locator("#restore").click();
    await page.waitForFunction(frames => window.zephProbe.frames > frames + 1, lost.frames);
    const resumed = await snapshot(page);
    assert.equal(resumed.state, "playing");
    assert.equal(resumed.error, null);
    assert.equal(resumed.locked, false);
    assert.equal(resumed.dragging, false);
    assert.deepEqual(errors, []);
}

async function main() {
    const {chromium} = require("playwright-core");
    const [url = "http://127.0.0.1:8765/", channel = "chrome"] = process.argv.slice(2);
    assert.match(url, /^https?:\/\/127\.0\.0\.1:\d+\/$/);
    const browser = await chromium.launch({channel, chromiumSandbox: true, headless: true});
    try {
        const page = await browser.newPage({viewport: {width: 1080, height: 760}});
        await verify(page, url);
        console.log("Pointer lock, drag release, retry and late refusal passed.");
    } finally {
        await browser.close();
    }
}

module.exports = verify;
if (require.main === module) main().catch(error => { console.error(error); process.exitCode = 1; });

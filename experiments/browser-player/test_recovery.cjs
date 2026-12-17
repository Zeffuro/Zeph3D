const assert = require("node:assert/strict");

function watchGraphics() {
    const device = GPUAdapter.prototype.requestDevice;
    const adapter = navigator.gpu.requestAdapter.bind(navigator.gpu);
    window.adapters = 0;
    navigator.gpu.requestAdapter = async options => {
        window.adapters++;
        if (window.refuse) return null;
        if (window.pause) await new Promise(resolve => { window.continueRestore = resolve; });
        return adapter(options);
    };
    GPUAdapter.prototype.requestDevice = async function (...args) {
        const gpu = await device.apply(this, args);
        window.lose = () => gpu.destroy();
        return gpu;
    };
}

async function verify(page, url) {
    const errors = [];
    page.on("pageerror", error => errors.push(error.message));
    await page.addInitScript(watchGraphics);
    const probe = () => page.evaluate(() => window.zephProbe);
    const wait = state => page.waitForFunction(value => window.zephProbe?.state === value,
        state, {polling: 50, timeout: 10000});
    const restore = page.getByRole("button", {name: "Restore graphics"});
    const lose = async () => {
        await page.evaluate(() => window.lose());
        await wait("blocked");
        assert.ok(await restore.isEnabled());
        const lost = await probe();
        assert.equal(lost.gpu.at(-1).reason, "device_lost");
        assert.equal(await page.evaluate(() => document.activeElement.id), "restore");
        return lost;
    };

    await page.goto(url);
    await wait("ready");
    const start = await probe();
    const origin = await page.evaluate(() => performance.timeOrigin);
    const requests = [];
    page.on("request", request => requests.push(request.url()));
    await page.locator("#play").click();
    await page.keyboard.down("w");
    await page.waitForFunction(() => window.zephProbe.position[1] < 4);
    const lost = await lose();
    assert.equal(lost.finishes, 0);
    await page.evaluate(() => { window.refuse = true; });
    await restore.click();
    await wait("blocked");
    assert.equal(await page.evaluate(() => window.adapters), 2);
    assert.ok(await restore.isEnabled());
    assert.match(await page.locator("#status").innerText(), /Try again/);
    await page.evaluate(() => {
        window.refuse = false;
        window.pause = true;
        const button = document.querySelector("#restore");
        button.click();
        button.click();
    });
    await wait("restoring");
    await page.waitForFunction(() => !!window.continueRestore);
    assert.equal(await page.evaluate(() => window.adapters), 3);
    assert.equal((await probe()).frames, lost.frames);
    await page.keyboard.press("a");
    await page.evaluate(() => { window.pause = false; window.continueRestore(); });
    await wait("playing");
    await page.waitForFunction(n => window.zephProbe.frames >= n + 10, lost.frames);
    await page.keyboard.up("w");
    const resumed = await probe();
    assert.equal(resumed.error, null);
    assert.equal(resumed.gpu.at(-1).stage, "ready");
    assert.deepEqual(resumed.position, lost.position);
    assert.equal(resumed.documentReadyMs, start.documentReadyMs);
    assert.equal(resumed.firstInputMs, lost.firstInputMs);
    assert.equal(await page.evaluate(() => document.activeElement.id), "game");

    const key = "zeph.signal-crossing.v1";
    await page.evaluate(key => new Promise(resolve => {
        navigator.locks.request(key, () => new Promise(release => {
            window.releaseSave = release;
            resolve();
        }));
    }), key);
    try {
        await page.keyboard.down("w");
        await wait("finished");
        await page.keyboard.up("w");
        const finished = await lose();
        assert.equal(finished.storage, "saving");
        assert.equal(finished.finishes, 1);
        await restore.click();
        await wait("finished");
        const restored = await probe();
        assert.equal(restored.storage, "saving");
        assert.equal(restored.finishes, 1);
        assert.equal(restored.soundsPlayed, finished.soundsPlayed);
        assert.deepEqual(restored.position, finished.position);
        assert.equal(restored.frames, finished.frames + 1);
    } finally {
        await page.evaluate(() => window.releaseSave());
    }
    await page.waitForFunction(() => window.zephProbe.storage === "saved");
    assert.equal((await probe()).finishes, 1);
    assert.equal(await page.evaluate(key => JSON.parse(localStorage.getItem(key)).finishes, key), 1);
    assert.equal(await page.evaluate(() => performance.timeOrigin), origin);
    assert.equal(await page.evaluate(() => window.adapters), 4);
    assert.deepEqual(requests, []);
    assert.deepEqual(errors, []);
}

async function main() {
    const {chromium} = require("playwright-core");
    const [url = "http://127.0.0.1:8765/", channel = "chrome"] = process.argv.slice(2);
    assert.match(url, /^https?:\/\/127\.0\.0\.1:\d+\/$/);
    const browser = await chromium.launch({channel, chromiumSandbox: true, headless: true});
    try {
        await verify(await browser.newPage({viewport: {width: 1080, height: 760}}), url);
        console.log("Graphics retry, resume and queued save passed.");
    } finally {
        await browser.close();
    }
}

module.exports = verify;
if (require.main === module) main().catch(error => { console.error(error); process.exitCode = 1; });

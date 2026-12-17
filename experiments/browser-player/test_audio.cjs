const assert = require("node:assert/strict");

function observeAudio() {
    const request = GPUAdapter.prototype.requestDevice;
    GPUAdapter.prototype.requestDevice = async function (...args) {
        const device = await request.apply(this, args);
        window.loseDevice = () => device.destroy();
        return device;
    };
    window.tones = {started: 0, ended: 0};
    window.AudioContext = class extends AudioContext {
        constructor(...args) {
            super(...args);
            window.context = this;
        }
        createOscillator() {
            const tone = super.createOscillator();
            const start = tone.start.bind(tone);
            tone.start = (...args) => {
                start(...args);
                window.tones.started++;
            };
            tone.addEventListener("ended", () => window.tones.ended++);
            return tone;
        }
    };
}

async function finish(page, count) {
    await page.keyboard.down("w");
    try {
        await page.waitForFunction(() => {
            const probe = window.zephProbe;
            return probe.state === "blocked" || (probe.state === "finished" && probe.storage !== "saving");
        }, null, {timeout: 10000});
    } finally {
        await page.keyboard.up("w");
    }
    const result = await page.evaluate(() => window.zephProbe);
    assert.equal(result.state, "finished", result.error);
    assert.equal(result.finishes, count);
    assert.equal(result.storage, "saved");
    assert.ok(await page.locator("#restart").isVisible());
    return result;
}

async function verify(page, url) {
    const errors = [];
    page.on("pageerror", error => errors.push(error.message));
    await page.addInitScript(observeAudio);
    await page.goto(url);
    await page.locator("#play").click();
    const retry = page.getByRole("button", {name: "Enable sound"});
    async function recoverGraphics() {
        const before = await page.evaluate(() => window.tones.started);
        await page.evaluate(() => window.loseDevice());
        await page.waitForFunction(() => window.zephProbe.state === "blocked", null, {polling: 50});
        assert.ok(await retry.isHidden());
        await page.locator("#restore").click();
        await page.waitForFunction(() => window.zephProbe.state === "finished");
        assert.ok(await retry.isVisible());
        assert.equal(await page.evaluate(() => window.tones.started), before);
    }
    const ready = () => page.waitForFunction(() =>
        window.zephProbe.audio === "ready" && window.context.state === "running");
    await ready();
    await page.evaluate(() => window.context.suspend());
    await page.waitForFunction(() => window.zephProbe.audio === "waiting", null, {timeout: 3000});
    assert.equal(await page.evaluate(() => window.zephProbe.state), "playing");
    assert.ok(await retry.isVisible());
    const first = await finish(page, 1);
    assert.equal(first.soundsPlayed, 0);
    assert.ok(await retry.isVisible(), "Suspended sound must offer a retry");
    assert.notEqual(first.audio, "ready");
    await recoverGraphics();

    await page.evaluate(() => { window.context.resume = () => Promise.resolve(); });
    await retry.click();
    assert.ok(await retry.isVisible());
    assert.equal(await page.evaluate(() => window.tones.started), 0);

    await page.evaluate(() => {
        window.context.resume = () => new Promise((_, reject) => {
            window.deny = () => reject(new Error("Late refusal"));
        });
    });
    await retry.click();
    await page.evaluate(() => { delete window.context.resume; });
    await retry.click();
    await ready();
    await page.evaluate(() => window.deny());
    await page.waitForFunction(() => window.tones.ended > 0);
    assert.deepEqual(await page.evaluate(() => window.tones), {started: 1, ended: 1});
    assert.equal(await page.evaluate(() => window.zephProbe.audio), "ready");
    assert.ok(await retry.isHidden());

    await page.locator("#restart").click();
    await ready();
    await page.evaluate(() => window.context.close());
    const second = await finish(page, 2);
    assert.equal(second.soundsPlayed, 1);
    assert.ok(await retry.isVisible());
    await page.locator("#restart").click();
    await ready();
    assert.equal(await page.evaluate(() => window.tones.started), 1);

    await page.evaluate(() => {
        window.context.createOscillator = () => { throw new Error("Audio unavailable"); };
    });
    const third = await finish(page, 3);
    assert.equal(third.soundsPlayed, 1);
    assert.ok(await retry.isVisible());
    await recoverGraphics();
    await page.evaluate(() => { delete window.context.createOscillator; });
    await retry.click();
    await page.waitForFunction(() => window.tones.ended === 2);
    assert.deepEqual(await page.evaluate(() => window.tones), {started: 2, ended: 2});
    await page.reload();
    await page.waitForFunction(() => window.zephProbe?.state === "ready");
    assert.equal(await page.evaluate(() => window.zephProbe.finishes), 3);
    assert.deepEqual(await page.evaluate(() => window.tones), {started: 0, ended: 0});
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
        console.log("Audio suspension, late refusal, Restart, cue failure and reload passed.");
    } finally {
        await browser.close();
    }
}

module.exports = verify;
if (require.main === module) main().catch(error => { console.error(error); process.exitCode = 1; });

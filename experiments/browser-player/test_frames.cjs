const assert = require("node:assert/strict");

function observeGpu() {
    const submit = GPUQueue.prototype.submit;
    window.submissions = 0;
    window.restartFocus = [];
    document.addEventListener("focusin", event => {
        if (event.target.id !== "restart") return;
        const {state, position, frames} = window.zephProbe;
        window.restartFocus.push({state, position, frames, submissions: window.submissions});
    });
    GPUQueue.prototype.submit = function (...args) {
        const result = submit.apply(this, args);
        window.submissions++;
        return result;
    };
    const request = GPUAdapter.prototype.requestDevice;
    GPUAdapter.prototype.requestDevice = async function (...args) {
        const device = await request.apply(this, args);
        window.loseDevice = () => device.destroy();
        return device;
    };
}

async function showsGate({png, finished}) {
    const image = new Image();
    image.src = "data:image/png;base64," + png;
    await image.decode();
    const {naturalWidth: width, naturalHeight: height} = image;
    const context = new OffscreenCanvas(width, height).getContext("2d", {willReadFrequently: true});
    context.drawImage(image, 0, 0);
    const pixels = context.getImageData(0, 0, width, height).data;
    const near = (x, y, color) => {
        const offset = (Math.floor(y * height) * width + Math.floor(x * width)) * 4;
        return color.every((channel, i) => Math.abs(pixels[offset + i] - channel) <= 32);
    };
    const sky = [44, 75, 89];
    const gold = [195, 150, 85];
    if (!near(0.5, 0.5, sky) || !near(0.5, 0.975, [112, 137, 148])) return false;
    // At the finish the posts reach the outer edges and the lintel is above the viewport.
    if (finished) {
        return near(0.015, 0.5, gold) && near(0.985, 0.5, gold)
            && near(0.042, 0.5, sky) && near(0.958, 0.5, sky) && near(0.5, 0.426, sky);
    }
    return near(0.445, 0.5, gold) && near(0.555, 0.5, gold) && near(0.5, 0.426, gold)
        && near(0.015, 0.5, [79, 134, 140]) && near(0.5, 0.85, [132, 157, 168]);
}

async function presented(page, state, reference) {
    const canvas = page.locator("#game");
    const deadline = performance.now() + 2000;
    while (performance.now() < deadline) {
        const remaining = Math.max(1, Math.ceil(deadline - performance.now()));
        let image;
        try {
            image = await canvas.screenshot({timeout: remaining});
        } catch (error) {
            if (error.name === "TimeoutError") break;
            throw error;
        }
        const current = await page.evaluate(() => window.zephProbe.state);
        assert.equal(current, state, "Player state changed during capture");
        const matches = reference ? reference.equals(image)
            : await page.evaluate(showsGate, {png: image.toString("base64"), finished: state === "finished"});
        if (matches) return image;
    }
    assert.fail(`The ${state} canvas did not present the expected Signal Crossing view`);
}

async function idle(page, state, reference) {
    const sample = () => page.evaluate(() => {
        const {state, frames, skippedFrames, position, intervals, activeIntervals, finishes} = window.zephProbe;
        return {state, frames, skippedFrames, position, intervals, activeIntervals, finishes, submissions: window.submissions};
    });
    const before = await sample();
    assert.equal(before.state, state);
    assert.ok(before.submissions > 0);
    const image = await presented(page, state, reference);
    await page.evaluate(async () => {
        for (let i = 0; i < 12; i++) await new Promise(requestAnimationFrame);
    });
    assert.ok(image.equals(await page.locator("#game").screenshot()), "The idle canvas changed");
    assert.deepEqual(await sample(), before, "The idle scene continued to draw");
    return {image, ...before};
}

async function restoreIdle(page, before, button) {
    await page.evaluate(() => window.loseDevice());
    await page.waitForFunction(() => window.zephProbe.state === "blocked", null, {polling: 50});
    assert.match(await page.locator("#status").innerText(), /Restore graphics/);
    assert.ok(await page.locator(button).isHidden());
    assert.equal(await page.evaluate(() => document.activeElement.id), "restore");
    await page.keyboard.press("Enter");
    await page.waitForFunction(state => window.zephProbe.state === state, before.state);
    assert.ok(await page.locator(button).evaluate(el => el === document.activeElement));
    const after = await idle(page, before.state, before.image);
    assert.equal(after.frames, before.frames + 1);
    assert.equal(after.finishes, before.finishes);
    assert.deepEqual(after.activeIntervals, before.activeIntervals);
    assert.deepEqual(after.position, before.position);
}

async function verify(page, url) {
    const errors = [];
    page.on("pageerror", error => errors.push(error.message));
    await page.addInitScript(observeGpu);
    await page.goto(url);
    await page.waitForFunction(() => window.zephProbe?.state === "ready");
    const spawn = await idle(page, "ready");
    assert.deepEqual(spawn.intervals, []);
    assert.equal(spawn.activeIntervals.count, 0);
    await page.locator("#play").click();
    await page.keyboard.down("w");
    try {
        await page.waitForFunction(() => {
            const {state, position: [x, z]} = window.zephProbe;
            return state === "finished" && Math.hypot(x, z + 8) <= 0.9;
        });
    } finally {
        await page.keyboard.up("w");
    }
    const finish = await idle(page, "finished");
    assert.deepEqual(await page.evaluate(() => window.restartFocus), [{
        state: "finished", position: finish.position, frames: finish.frames, submissions: finish.submissions,
    }], "Restart received focus before the final scene was submitted");
    assert.equal(finish.finishes, 1);
    assert.ok(finish.position[1] < spawn.position[1]);
    assert.ok(!finish.image.equals(spawn.image));
    assert.ok(finish.intervals.length > 0 && finish.intervals.length <= 400);
    assert.ok(finish.intervals.every(ms => ms > 0));
    const timing = finish.activeIntervals;
    assert.equal(finish.intervals.length, Math.min(timing.count, 400));
    assert.ok(timing.longestMs >= Math.max(...finish.intervals));
    assert.ok(timing.overBudget >= finish.intervals.filter(ms => ms > timing.budgetMs).length);
    await restoreIdle(page, finish, "#restart");
    await page.locator("#restart").click();
    await page.waitForFunction(({frames, position}) => {
        const probe = window.zephProbe;
        return probe.frames > frames && probe.position.every((v, i) => v === position[i]);
    }, {frames: finish.frames, position: spawn.position});
    await presented(page, "playing", spawn.image);
    await page.reload();
    await page.waitForFunction(() => window.zephProbe?.state === "ready");
    const reopened = await idle(page, "ready", spawn.image);
    assert.equal(reopened.finishes, 1);
    assert.deepEqual(reopened.intervals, []);
    assert.deepEqual(reopened.activeIntervals, spawn.activeIntervals);
    assert.ok(reopened.image.equals(spawn.image));
    await restoreIdle(page, reopened, "#play");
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
        console.log("Idle presentation, active timing, Restart, reload and idle device loss passed.");
    } finally {
        await browser.close();
    }
}

module.exports = verify;
module.exports.showsGate = showsGate;
if (require.main === module) main().catch(error => { console.error(error); process.exitCode = 1; });

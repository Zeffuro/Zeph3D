const assert = require("node:assert/strict");

async function verify(page, url) {
    const errors = [];
    page.on("pageerror", error => errors.push(error.message));
    await page.goto(url);
    await page.waitForFunction(() => window.zephProbe?.state === "ready");
    await page.evaluate(() => {
        const request = window.requestAnimationFrame.bind(window);
        const clock = window.testClock = {frames: 0, time: 0};
        // Keep real draws, but deliver two slow intervals just beyond the initial sample.
        window.requestAnimationFrame = callback => request(() => {
            const i = window.zephProbe.state === "playing" ? clock.frames++ : -1;
            clock.time += i === 401 ? 18 : i === 402 ? 125 : 8;
            callback(clock.time);
        });
    });
    const sample = () => page.evaluate(() => ({frames: testClock.frames, probe: zephProbe}));
    await page.locator("#play").click();
    await page.waitForFunction(() => testClock.frames >= 404, null, {polling: 50});
    const active = await sample();
    assert.equal(active.probe.state, "playing");
    assert.deepEqual(active.probe.intervals, Array(400).fill(8));
    const expected = count => ({count, longestMs: 125, budgetMs: 16.7, overBudget: 2});
    assert.deepEqual(active.probe.activeIntervals, expected(active.frames - 1));

    await page.keyboard.down("w");
    try {
        await page.waitForFunction(() => zephProbe.state === "finished", null, {polling: 50});
    } finally {
        await page.keyboard.up("w");
    }
    const finish = await sample();
    assert.deepEqual(finish.probe.activeIntervals, expected(finish.frames - 1));
    await page.evaluate(() => { testClock.time += 5000; });
    await page.locator("#restart").click();
    await page.waitForFunction(n => testClock.frames > n + 4, finish.frames, {polling: 50});
    const resumed = await sample();
    assert.equal(resumed.probe.state, "playing");
    assert.deepEqual(resumed.probe.activeIntervals, expected(resumed.frames - 2));
    assert.deepEqual(resumed.probe.intervals, active.probe.intervals);
    await page.reload();
    await page.waitForFunction(() => window.zephProbe?.state === "ready");
    assert.deepEqual(await page.evaluate(() => zephProbe.activeIntervals),
        {count: 0, longestMs: 0, budgetMs: 16.7, overBudget: 0});
    assert.deepEqual(errors, []);
}

async function main() {
    const {chromium} = require("playwright-core");
    const [url = "http://127.0.0.1:8765/", channel = "chrome"] = process.argv.slice(2);
    assert.match(url, /^https?:\/\/127\.0\.0\.1:\d+\/$/);
    const browser = await chromium.launch({channel, chromiumSandbox: true, headless: true});
    try {
        await verify(await browser.newPage(), url);
        console.log("Late intervals, idle exclusion, Restart and reload passed.");
    } finally {
        await browser.close();
    }
}

module.exports = verify;
if (require.main === module) main().catch(error => { console.error(error); process.exitCode = 1; });

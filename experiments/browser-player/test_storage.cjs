const assert = require("node:assert/strict");

const key = "zeph.signal-crossing.v1";
const record = finishes => JSON.stringify({version: 1, finishes});

async function finish(page, expected = "saved") {
    await page.bringToFront();
    const state = await page.evaluate(() => window.zephProbe.state);
    await page.locator(state === "ready" ? "#play" : "#restart").click();
    await page.waitForFunction(() => {
        const probe = window.zephProbe;
        return probe.state === "playing" && probe.position[1] === 5;
    });
    await page.keyboard.down("w");
    try {
        await page.waitForFunction(expected => {
            const probe = window.zephProbe;
            return probe.state === "finished" && probe.storage === expected && probe.position[1] < -7;
        }, expected, {timeout: 15000});
    } finally {
        await page.keyboard.up("w");
    }
}

async function check(page, count, saved, note = "") {
    const result = await page.evaluate(key => ({
        count: window.zephProbe.finishes,
        text: document.querySelector("#finishes").innerText,
        saved: localStorage.getItem(key),
    }), key);
    assert.deepEqual(result, {count, text: `Finishes ${count}${note}`, saved});
}

async function verify(context, url) {
    const errors = [];
    const first = await context.newPage();
    const second = await context.newPage();
    const ready = page => page.waitForFunction(() => window.zephProbe?.state === "ready");
    const set = value => first.evaluate(([key, value]) => {
        if (value === null) localStorage.removeItem(key);
        else localStorage.setItem(key, value);
    }, [key, value]);
    for (const page of [first, second]) {
        page.on("pageerror", e => errors.push(e.message));
        await page.goto(url);
        await ready(page);
        await check(page, 0, null);
    }

    await finish(first);
    await finish(first);
    await check(first, 2, record(2));
    await finish(second);
    await check(second, 3, record(3));
    await first.bringToFront();
    await first.waitForFunction(() => window.zephProbe.finishes === 3);
    await check(first, 3, record(3));

    // Let both tabs reach the goal before either can write.
    await first.evaluate(key => new Promise(resolve => {
        navigator.locks.request(key, () => new Promise(release => {
            window.releaseSave = release;
            resolve();
        }));
    }), key);
    try {
        await finish(first, "saving");
        await finish(second, "saving");
        await check(second, 4, record(3), " (saving)");
        await finish(second, "saving");
        await check(second, 5, record(3), " (saving)");
    } finally {
        await first.evaluate(() => window.releaseSave());
    }
    await second.waitForFunction(() => window.zephProbe.storage === "saved");
    await check(second, 6, record(6));
    await second.reload();
    await ready(second);
    await check(second, 6, record(6));

    await set(null);
    await first.evaluate(() => {
        const fill = size => {
            try {
                localStorage.setItem("filler", "x".repeat(size));
                return true;
            } catch (error) {
                if (error.name !== "QuotaExceededError") throw error;
                return false;
            }
        };
        let low = 0, high = 8 * 1024 * 1024;
        if (fill(high)) throw new Error("Quota exceeded the test's filler limit");
        while (high - low > 1) {
            const mid = Math.floor((high + low) / 2);
            if (fill(mid)) low = mid;
            else high = mid;
        }
        if (!low) throw new Error("Storage unavailable before the quota test");
    });
    const unsaved = " (this session only)";
    await finish(second, "session-only");
    await check(second, 1, null, unsaved);
    await first.evaluate(() => localStorage.removeItem("filler"));
    await finish(first);
    await check(first, 1, record(1));
    await second.bringToFront();
    await second.waitForFunction(() => window.zephProbe.finishes === 2);
    await check(second, 2, record(1), unsaved);
    await finish(second);
    await check(second, 3, record(3));

    await second.evaluate(key => localStorage.removeItem(key), key);
    await finish(second);
    await check(second, 1, record(1));
    for (const invalid of ['{"version":2,"finishes":27}', "{", record(-1)]) {
        await set(invalid);
        await second.reload();
        await ready(second);
        await finish(second, "session-only");
        await check(second, 1, invalid, unsaved);
    }
    await set(record(999999));
    await finish(second);
    await check(second, 1000000, record(1000000));
    await second.reload();
    await ready(second);
    await check(second, 1000000, record(1000000));

    await set(record(9));
    await second.reload();
    await ready(second);
    await second.evaluate(() => {
        Object.defineProperty(navigator, "locks", {value: undefined, configurable: true});
        const get = Storage.prototype.getItem;
        Storage.prototype.getItem = () => { throw new Error("Read unavailable"); };
        window.restoreReads = () => { Storage.prototype.getItem = get; };
    });
    await finish(second, "session-only");
    await second.evaluate(() => window.restoreReads());
    await check(second, 10, record(9), unsaved);
    await second.evaluate(key => localStorage.setItem(key, JSON.stringify({version: 1, finishes: 11})), key);
    await finish(second);
    await check(second, 13, record(13));
    assert.deepEqual(errors, []);
}

async function main() {
    const {chromium} = require("playwright-core");
    const [url = "http://127.0.0.1:8765/", channel = "chrome"] = process.argv.slice(2);
    assert.match(url, /^https?:\/\/127\.0\.0\.1:\d+\/$/);
    const browser = await chromium.launch({channel, chromiumSandbox: true, headless: true});
    try {
        const context = await browser.newContext({viewport: {width: 1080, height: 760}});
        await verify(context, url);
        console.log("Shared progress, delayed saves, quota recovery, live clear and record preservation passed.");
    } finally {
        await browser.close();
    }
}

module.exports = verify;
if (require.main === module) main().catch(error => { console.error(error); process.exitCode = 1; });

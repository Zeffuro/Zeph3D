const assert = require("node:assert/strict");
const fs = require("node:fs/promises");

async function main() {
    const bytes = await fs.readFile(process.argv[2]);
    const module = await WebAssembly.compile(bytes);
    assert.deepEqual(WebAssembly.Module.imports(module), []);
    const first = (await WebAssembly.instantiate(module)).exports;
    const second = (await WebAssembly.instantiate(module)).exports;
    const scene = [0, 5, -7, -9.5, 7, 5.5, 0, -8, 0.9];
    assert.equal(first.setup(...scene), 1);
    assert.equal(second.setup(...scene), 1);
    assert.throws(() => first.memory.grow(64), RangeError);

    function finish(guest) {
        assert.equal(guest.position_z(), 5);
        assert.equal(guest.step(3, 0), 0);
        assert.equal(guest.position_z(), 5);
        for (let tick = 1; tick <= 240; tick++) {
            if (guest.step(1, 0)) return [tick, guest.position_x(), guest.position_z()];
        }
        assert.fail("The guest never reached the goal.");
    }

    const outcome = finish(first);
    assert.deepEqual(finish(second), outcome);
    assert.equal(first.setup(...scene.slice(0, -1), NaN), 0);
    assert.equal(first.position_z(), outcome[2]);
    first.restart();
    assert.deepEqual(finish(first), outcome);
    console.log(JSON.stringify({bytes: bytes.length, imports: [], finishTick: outcome[0], position: outcome.slice(1)}));
}

main().catch(error => { console.error(error); process.exitCode = 1; });

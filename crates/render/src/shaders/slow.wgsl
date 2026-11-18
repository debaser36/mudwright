// Test hook: keeps the GPU busy for a while each frame, so frames stay in flight.

struct Busy {
    iterations: u32,
    value: u32,
}

@group(0) @binding(0) var<storage, read_write> busy: Busy;

@compute @workgroup_size(1)
fn slow() {
    var x = busy.value;
    for (var i = 0u; i < busy.iterations; i++) {
        x = x * 1664525u + 1013904223u;
    }
    busy.value = x;
}

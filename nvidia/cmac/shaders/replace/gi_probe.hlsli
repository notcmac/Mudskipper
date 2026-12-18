// 2026-12-15: each positive insertion takes the first minimum slot. The
// occupied slots form a prefix since no insertion ever writes zero. Consume
// it in exactly x,y,z,w order, then present the fallback once. This avoids
// indexing two four-way select chains and revisiting empty probe slots.
bool gi_next_probe(inout int4 ids, inout float4 weights, int fallback, out int pid, out float pw)
{
    pw = weights.x;
    bool atFallback = pw == 0.0f;
    pid = select(atFallback, fallback, ids.x);
    ids = int4(ids.yzw, -1);
    weights = float4(weights.yzw, 0.0f);
    return atFallback;
}

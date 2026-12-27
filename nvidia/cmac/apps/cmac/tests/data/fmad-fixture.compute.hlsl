// The FMad unmark step's test input (cmac build_support/fmad_unmark.rs): two precise FMads, one plain
// FMad and precise square roots, so the step must take the mark off the FMads only.
RWByteAddressBuffer io : register(u0);

[numthreads(32, 1, 1)]
void main(uint i : SV_DispatchThreadID) {
    float a = asfloat(io.Load(i * 16));
    float b = asfloat(io.Load(i * 16 + 4));
    float c = asfloat(io.Load(i * 16 + 8));
    precise float m = mad(a, b, c);
    precise float r = sqrt(abs(m));
    precise float n = mad(r, a, m);
    float p = mad(c, c, b);
    io.Store(i * 16 + 12, asuint(n + p));
}

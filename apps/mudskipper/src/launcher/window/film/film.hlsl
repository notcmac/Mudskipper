// The opening film's shaders: the mudskipper and the name as solids in a dark
// studio at dusk. After Tequila's launcher/src/logo3d.ts (recompdev,
// GPL-3.0-or-later), written for Direct3D 11 with Mudskipper's own colours, a
// picture on the fish's face, and a landing on the page's own logo and name.
// (2026-12-26.)

cbuffer Film : register(b0) {
    float4x4 camera; // column by column
    float4 eye;
    float deep, level, front, sweep; // level: 0 solid, 1 as flat as the page's
    float dusk, time, dawn, open;
    float2 pillow;
    float2 heart;   // the logo's middle on the screen, y upwards
    float aspect, shine, keep, spare;
    float4 piece;   // this solid's own size and place on the screen, for the landing
    float4 sheet;   // its face: left, bottom, width, height
    float4 kind;    // 0 the fish / 1 the name; the name's middle height; its horizon's scale; the bevel's scale
    float4 art;     // the picture's left, top and side
    float4 ink;     // the page's colour for the name
    float4 walk;    // the glow's step and mode
};

Texture2D one : register(t0);
Texture2D two : register(t1);
Texture2D three : register(t2);
SamplerState smooth_all : register(s0);

// Pictures between two passes hold square roots, halved: 8 bits are then
// enough for the darks, and highlights may be twice as bright as white.
float3 pack(float3 c) { return sqrt(clamp(c, 0, 2) * .5); }
float3 unpack(float3 c) { return c * c * 2; }

float hash(float2 p) {
    float3 q = frac(p.xyx * .1031);
    q += dot(q, q.yzx + 33.33);
    return frac((q.x + q.y) * q.z);
}

float noise(float2 p) {
    float2 i = floor(p), f = frac(p);
    f = f * f * (3 - 2 * f);
    return lerp(lerp(hash(i), hash(i + float2(1, 0)), f.x), lerp(hash(i + float2(0, 1)), hash(i + float2(1, 1)), f.x), f.y);
}

// ------------------------------------------------------------------- solids

struct Solid {
    float4 at : SV_Position;
    float3 place : PLACE;
    centroid float4 normal : NORMAL;
};

float4 seen(float3 p) {
    float4 c = mul(camera, float4(p, 1));
    c.xy = c.xy * piece.xy + c.w * piece.zw;
    return c;
}

Solid solid_vs(float3 place : PLACE, float4 normal : NORMAL) {
    Solid o;
    float edge = 2.3 * kind.w;
    if (place.z < -2.4 * kind.w) place.z = (place.z + edge) * deep - edge;
    place.z *= 1 - level;
    o.place = place;
    o.normal = normal;
    o.at = seen(place);
    return o;
}

Solid face_vs(uint id : SV_VertexID) {
    Solid o;
    o.place = float3(sheet.xy + float2(id & 1, id >> 1) * sheet.zw, 0);
    o.normal = float4(0, 0, 1, 0);
    o.at = seen(o.place);
    return o;
}

float4 mask_ps() : SV_Target { return 0; }

static const float3 REST = float3(45.7, -249.9, 1126.);
static const float3 KEY = float3(-.6275, .7735, -.09);

float3 sky(float w) {
    float soft = max(fwidth(w), .35) * .8;
    float x = clamp(abs(w) / 240., .002, .998);
    return lerp(one.Sample(smooth_all, float2(x, .75)).rgb, one.Sample(smooth_all, float2(x, .25)).rgb, smoothstep(-soft, soft, w));
}

// What the bevel and the walls see: a large soft light on the upper left,
// night below, an orange light on the right and a violet one on the left.
float3 around(float3 r) {
    float3 c = lerp(float3(.020, .010, .040), float3(.095, .040, .150), smoothstep(-.35, -1., r.y));
    c = lerp(c, float3(.36, .16, .34), smoothstep(.12, .75, r.y));
    c = lerp(c, float3(1.12, 1.05, 1.08), smoothstep(.12, .5, dot(r, KEY)));
    c += dusk * float3(1.45, .48, .22) * pow(max(dot(r, float3(.94, -.1, .32)), 0), 4);
    c += dusk * float3(.52, .22, 1.25) * pow(max(dot(r, float3(-.83, -.45, .33)), 0), 4);
    return c;
}

// The fish's picture at a place of it.
float3 picture(float2 at) {
    float4 p = three.Sample(smooth_all, float2(at.x - art.x, art.y - at.y) / art.z);
    return p.rgb / max(p.a, .02);
}

float4 light(float3 place, float4 screen, float band, float3 c, float metal) {
    float across = place.x - .35 * place.y;
    // The light runs over the solids from left to right: night before, lit
    // behind. Then a narrow glint follows.
    float ahead = front - across;
    float lit = smoothstep(0, 120, ahead);
    float crest = exp(-ahead * ahead / 900);
    float3 night = c * float3(.030, .018, .048) + dusk * float3(.075, .025, .10) * smoothstep(2.4, .3, band) * step(.001, band);
    c = lerp(night, c, lit) + crest * metal * (c * float3(1.25, .85, .9) + float3(.22, .08, .09));
    float glint = (sweep - across) / 15;
    float second = (sweep - 40 - across) / 5;
    c += (exp(-glint * glint) * float3(1, .88, .92) * .75 + exp(-second * second) * float3(.35, .22, .26)) * metal * (1 - level);
    return float4(pack(c) + (hash(screen.xy) - .5) / 255, 1);
}

float4 side_ps(Solid i) : SV_Target {
    float3 view = normalize(i.place - eye.xyz);
    float band = i.normal.w;
    float3 n = normalize(i.normal.xyz);
    float3 r = reflect(view, n);
    float2 out_ = normalize(i.normal.xy + 1e-4);
    float upper = dot(out_, float2(-.62, .785));
    float3 c;
    float metal;
    if (band < 2.6) {
        c = around(r);
        c = lerp(c, float3(1, .95, .97), smoothstep(.7, .15, band) * .82);
        float3 rim = lerp(float3(.74, .60, .70), float3(.24, .12, .28), smoothstep(-.1, .6, upper));
        c = lerp(c, rim, smoothstep(1.25, 1.8, band) * .85);
        metal = 1;
    } else {
        float depth = saturate((-2.3 * kind.w - i.place.z) / (21.7 * kind.w * max(deep * (1 - level), .01)));
        // Bent walls show the light as upright bars, straight ones one tone.
        float turn = atan2(out_.y, out_.x);
        float bars = .5 + .28 * sin(turn * 9 + 1.2) + .22 * sin(turn * 17 + depth * 1.5);
        c = lerp(float3(.014, .007, .026), float3(.200, .092, .235), smoothstep(.04, .95, depth) * (.45 + .75 * bars));
        c += float3(.44, .28, .34) * pow(bars, 4) * smoothstep(.1, .8, depth) * .55;
        c += around(r) * dusk * .3 * (.3 + .7 * depth);
        float graze = pow(1 - abs(dot(view, n)), 2.5);
        c += dusk * graze * lerp(float3(.42, .16, 1.), float3(1., .36, .16), smoothstep(-.5, .5, n.x)) * .55;
        metal = .5;
    }
    float3 flat = kind.x > .5 ? ink.rgb : picture(i.place.xy);
    c = lerp(c, flat, smoothstep(.35, 1, level));
    return light(i.place, i.at, max(band, .01), c, metal * (1 - level));
}

float4 face_ps(Solid i) : SV_Target {
    float3 view = normalize(i.place - eye.xyz);
    float2 slope = two.Sample(smooth_all, float2(i.place.x - sheet.x, sheet.y + sheet.w - i.place.y) / sheet.zw).xy * 2;
    slope *= pillow.x + pillow.y * min(dot(slope, slope), 1.6);
    float3 r = reflect(view, normalize(float3(-slope, 1)));
    // Seen from the resting place, a flat face shows the picture itself.
    float2 turn = r.xy - normalize(i.place - REST).xy;
    float bend = 260 * (turn.y - .2 * turn.x);
    float3 c;
    float metal;
    if (kind.x > .5) {
        // The name in chrome: the dusk over its own horizon.
        float3 chrome = sky((i.place.y - kind.y - .035 * i.place.x) * kind.z + bend);
        c = lerp(chrome, ink.rgb, smoothstep(.1, .9, level));
        metal = .7;
    } else {
        // The fish in enamel: its own picture under a clear coat.
        float3 coat = sky(i.place.y - 30 - .2 * i.place.x + 1.6 * bend);
        float steep = pow(1 - saturate(-view.z), 2);
        float3 own = picture(i.place.xy);
        c = lerp(own * .92 + coat * (.07 + .5 * steep) * (1 - .55 * (1 - dusk)), own, level);
        metal = .42;
    }
    return light(i.place, i.at, 0, c, metal * (1 - level));
}

// ----------------------------------------------------------------- pictures

struct Screen {
    float4 at : SV_Position;
    float2 uv : UV;
};

Screen screen_vs(uint id : SV_VertexID) {
    Screen o;
    o.uv = float2(id << 1 & 2, id & 2);
    o.at = float4(o.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return o;
}

struct Sprite {
    float4 at : SV_Position;
    float2 uv : UV;
    nointerpolation float4 ink : INK;
};

Sprite sprite_vs(uint id : SV_VertexID, float4 box : BOX, float4 colour : INK) {
    Sprite o;
    o.uv = float2(id & 1, id >> 1) * 2 - 1;
    o.ink = colour;
    o.at = float4(box.xy + o.uv * box.zw, 0, 1);
    return o;
}

// A light far out of focus, or a star (a negative last part of its colour).
float4 sprite_ps(Sprite i) : SV_Target {
    float r = length(i.uv);
    float light;
    if (i.ink.a < 0) {
        float2 a = abs(i.uv), b = abs(float2(i.uv.x + i.uv.y, i.uv.x - i.uv.y)) * .7071;
        float rays = exp(-a.x * 85) * exp(-a.y * 3.6) + exp(-a.y * 85) * exp(-a.x * 4.4)
            + .5 * (exp(-b.x * 110) * exp(-b.y * 10) + exp(-b.y * 110) * exp(-b.x * 10));
        light = (rays + exp(-r * r * 420) * 1.6 + exp(-r * 13) * .3) * pow(max(1 - r, 0), 1.5);
    } else {
        light = smoothstep(1, 1 - i.ink.a, r) * (.62 + .38 * smoothstep(.35, .95, r));
    }
    return float4(i.ink.rgb * light, 0);
}

float4 taken(float2 uv, float x, float y) { return one.Sample(smooth_all, uv + walk.xy * float2(x, y)); }

float4 glow_ps(Screen i) : SV_Target {
    float2 u = i.uv;
    if (walk.z > 1.5) {
        return (taken(u, -1, 0) + taken(u, 1, 0) + taken(u, 0, -1) + taken(u, 0, 1)
            + 2 * (taken(u, -.5, -.5) + taken(u, .5, -.5) + taken(u, -.5, .5) + taken(u, .5, .5))) / 12;
    }
    float4 c = (4 * taken(u, 0, 0) + taken(u, -.5, -.5) + taken(u, .5, -.5) + taken(u, -.5, .5) + taken(u, .5, .5)) / 8;
    if (walk.z < .5) c.rgb = max(c.rgb - .60, 0) * 1.9;
    return c;
}

float3 srgb(float3 c) { return lerp(c * 12.92, 1.055 * pow(max(c, 1e-5), 1 / 2.4) - .055, step(.0031308, c)); }

// The studio: plum night that darkens towards the edges, and the last light
// of dusk as a haze behind the logo, orange at its heart, rose and violet
// around it.
float3 studio(float2 at) {
    float2 p = (at - heart) * float2(aspect, 1);
    float3 c = lerp(float3(.0078, .0044, .0150), float3(.0026, .0020, .0046), smoothstep(0, 1, length(p * float2(.66, 1))));
    float haze = noise(p * 1.7 + float2(time * .09, 4)) * .65 + noise(p * 3.6 - float2(time * .07, 0)) * .35;
    float2 violet = (p + float2(.14, -.02)) * float2(.62, 1.05);
    float2 rose = (p - float2(.13, .01)) * float2(.70, 1.35);
    c += float3(.026, .006, .042) * exp(-dot(violet, violet) * 6.5) * dawn;
    c += float3(.105, .020, .038) * exp(-dot(rose, rose) * 10) * (.70 + .60 * haze) * dawn;
    return c;
}

// Everything together, over the page: colour times opacity, and opacity. The
// glow adds to what is under it.
float4 final_ps(Screen i) : SV_Target {
    float4 e = one.Sample(smooth_all, i.uv);
    float3 c = e.a > .003 ? unpack(e.rgb / e.a) * e.a : 0;
    float bare = (1 - e.a) * open;
    if (bare > .002) c += (studio(float2(i.uv.x, 1 - i.uv.y)) + unpack(two.Sample(smooth_all, i.uv).rgb)) * bare;
    float a = e.a + bare;
    float3 glow = unpack(three.Sample(smooth_all, i.uv).rgb) * shine;
    c = (a > .002 ? c / a : 0) + glow;
    c = lerp(c, .9 + .1 * (1 - exp(-(c - .9) / .1)), step(.9, c));
    c = srgb(c) * a + srgb(min(glow, 1)) * (1 - a);
    c += (hash(i.at.xy + frac(time) * 61) + hash(i.at.yx + 17) - 1) * (1.6 / 255.) * open;
    return float4(max(c, 0), a) * keep;
}

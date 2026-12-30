// The layer's use of D3D12 Memory Allocator (D3D12MemAlloc.h, D3D12MemAlloc.cpp: AMD's, v3.3.0, as
// released but for one change, marked `cmac:`, in `BlockMetadata_TLSF::CreateAllocationRequest`
// (LarpCity #3700, 2026-12-12, round 8); LICENSE.txt, NOTICES.txt), as C functions for
// `cmac_gpu::texheap`.
//
// A texture is placed in a piece of a heap of one of three pools of the allocator's: by what the heap
// may hold (textures that are targets, and those that are not: as the lowest heap tier wants them),
// and the textures placed on 4 KiB apart from the others (below).
// The pools have a fixed heap size. That is what keeps the allocator's own budget rule out: in its
// default pools, and in a pool that sizes its heaps itself, an allocation made while the process is
// over the system's budget gets a heap of its own before the heaps there are looked at
// (`CalcAllocationParams`, `AllocateMemory`), so their free space is never taken again and every
// texture is a heap. A pool with a fixed heap size has no such path. Whether a pool may make a heap
// is the caller's word (`grow`).
//
// A small texture is placed on 4 KiB where the host allows it (`on_4k`): at the default alignment
// every texture takes a multiple of 64 KiB, and most streamed textures are smaller than that. The
// allocator asks for it only on its own `CreateResource` path, which would own the texture; here
// the caller's `AllocateMemory` is given the sizes the device answers. These textures have heaps of
// their own: tens of thousands of pieces of a few KiB, taken and given back among pieces of
// megabytes, leave free space in which no large texture fits, and a heap is then made for one with
// hundreds of megabytes free (a drive as a Series S: 12 heaps made so with 600 to 870 MB free).
//
// The piece is the texture's private data, so it goes back to the allocator when the host destroys
// the texture, whoever held it last.
//
// Size-segregated pools (`segregated`, `CMAC_TEX_POOLS`, default on): from vodka (skuza-oss/vodka,
// GPL-3.0-or-later) ed07de8, its "8 GB VRAM size-segregated heaps", ported 2026-12-10. The textures
// that are no targets are split further by size into pools of their own heap sizes, so pieces of a
// few hundred KiB coming and going do not leave holes in the heaps that megabyte textures need: on
// an 8 GB card a heap was made for a large texture while the heaps there were had hundreds of MB
// free in pieces too small for it. Pieces are taken best-fit (`ALLOCATION_FLAG_STRATEGY_MIN_MEMORY`),
// textures of several samples always get a heap of their own (the allocator's recommended pool flag
// for them), and with heaps over 32 MiB a texture over 16 MiB that is no target gets a heap of its
// own rather than most of a pool's heap. Off: the three pools of one heap size, as before.
//
// Tight alignment (`tight`, `CMAC_TIGHT_ALIGNMENT=1`, default off): from MiniXS (Androtim/MiniXS,
// GPL-3.0-or-later) f3e870a (its #577), which took it from VictoryX-dev/Revive 2b176f0 and 4087b70 (its
// #67 and #86, by Szabolcs05); ported 2026-12-10. Where the runtime and the driver have D3D12's tight
// alignment (Agility SDK 1.616 and later), a texture that is no target is asked for with
// `D3D12_RESOURCE_FLAG_USE_TIGHT_ALIGNMENT` and placed in the size and at the alignment the device
// answers for that, where it is less than the texture would take otherwise (`on_tight`). At the
// default alignment every texture over 64 KiB takes a multiple of 64 KiB, half of that lost on average.
// The flag and the feature are named here by their values: the SDK headers this is built with may be
// older than the runtime it runs on. (The allocator's own tight alignment is compiled out with such
// headers, and would take its own `CreateResource` path, which is not the one used here.)
//
// Nearly empty heaps (`CMAC_COMPACT_TEXTURES`, default on): from Darner (GPL-3.0-or-later) bfa34126 and
// 6eeac56c, after LarpCity pull request 5691 as vodka has it; ported 2026-12-25. A heap goes back to the
// system only when it is empty, and a few long-lived textures keep a whole one. So each piece is
// counted with its heap (`Piece`, `Heaps::taken`), the heaps that hold least can be named
// (`cmac_d3d12ma_sparse`), and a texture of one can be placed again in the free space of a heap that
// holds more (`cmac_d3d12ma_relocate`), for `crate::mips` `compact` to copy it there. (Ours: the pools
// have heaps of several sizes, so how full a heap is goes by its own pool's size.)
#include "D3D12MemAlloc.h"

#include <algorithm>
#include <atomic>
#include <mutex>
#include <new>
#include <unordered_map>
#include <vector>

// `D3D12_RESOURCE_FLAG_USE_TIGHT_ALIGNMENT` and `D3D12_FEATURE_D3D12_TIGHT_ALIGNMENT` with its data
// (`D3D12_FEATURE_DATA_TIGHT_ALIGNMENT`: the support tier), as the Agility SDK 1.616 headers have them
// (MiniXS f3e870a, 2026-12-10).
static const D3D12_RESOURCE_FLAGS TIGHT_ALIGNMENT_FLAG = static_cast<D3D12_RESOURCE_FLAGS>(0x400);
static const D3D12_FEATURE TIGHT_ALIGNMENT_FEATURE = static_cast<D3D12_FEATURE>(54);
struct TightAlignmentFeature {
    UINT32 SupportTier;
};

// Whether the runtime and the driver place resources with tight alignment (tier 1 or more). A
// runtime that does not know the feature fails the question.
static bool tight_alignment_supported(ID3D12Device* device) {
    TightAlignmentFeature feature = {};
    const HRESULT hr = device->CheckFeatureSupport(TIGHT_ALIGNMENT_FEATURE, &feature, sizeof(feature));
    return SUCCEEDED(hr) && feature.SupportTier >= 1;
}

// {5C2E8E1B-93F4-4B0C-A6D1-3E7F0B2A9C44}
static const GUID PIECE = { 0x5c2e8e1b, 0x93f4, 0x4b0c, { 0xa6, 0xd1, 0x3e, 0x7f, 0x0b, 0x2a, 0x9c, 0x44 } };

struct Heaps {
    D3D12MA::Allocator* allocator;
    // Not segregated: [0] textures that are no targets, [1] targets, [2] textures placed on 4 KiB (no
    // targets); [3] and [4] none.
    // Segregated (vodka ed07de8, 2026-12-10), heap sizes for `block` (the largest) of 64 MiB, and of
    // 32 MiB (vodka's compact size for a card under 10 GiB):
    // [0] no targets, 1 MiB or less             -> block / 2 (32 MiB; 16 MiB)
    // [1] targets, `block` or less                -> block     (64 MiB; 32 MiB)
    // [2] no targets, placed on 4 KiB (128 KiB or less) -> block / 4 (16 MiB; 8 MiB)
    // [3] no targets, over 1 MiB up to 4 MiB     -> block / 2 (32 MiB; 16 MiB)
    // [4] no targets, over 4 MiB                 -> block     (64 MiB; 32 MiB)
    D3D12MA::Pool* pools[5];
    UINT64 block;
    int segregated;
    // Tight alignment asked for (`CMAC_TIGHT_ALIGNMENT=1`) and there (MiniXS f3e870a, 2026-12-10).
    int tight;
    // The targets' heaps at `D3D12_RESIDENCY_PRIORITY_HIGH` (`CMAC_RESIDENCY_PLACED_HEAPS=1`; LarpCity
    // #3288 cfd3e7c4, 2026-12-12, round 8); 2: with their size, as Windows ranks targets (`target_rank`).
    int target_priority;
    // The size of a heap of each pool.
    UINT64 sizes[5];
    // The bytes of the pieces taken in each heap of the pools, and the heap's pool (Darner bfa34126,
    // 2026-12-25); a texture's own heap too, of pool -1 (`cmac_d3d12ma_heaps_held`).
    struct Held {
        UINT64 taken;
        int pool;
    };
    std::mutex lock;
    std::unordered_map<ID3D12Heap*, Held> taken;
};

// The pools whose textures may move: all but the targets' (Darner bfa34126, 2026-12-25).
static bool moves(int pool) { return pool == 0 || pool >= 2; }

// A texture's piece, as its private data: the allocator's allocation and, for a piece of a pool's
// heap, its count in `Heaps::taken`, both given back with the last reference (Darner bfa34126,
// 2026-12-25; the allocation itself was the private data before).
struct Piece final : IUnknown {
    std::atomic<ULONG> refs{1};
    Heaps* heaps;
    D3D12MA::Allocation* allocation;
    ID3D12Heap* heap;
    UINT64 size;
    // The pool it is of; -1: a heap of its own.
    int pool;

    // Counting it is the last step: where that throws, nothing is counted.
    Piece(Heaps* h, D3D12MA::Allocation* a, int p) : heaps(h), allocation(a), heap(a->GetHeap()), size(a->GetSize()), pool(p) {
        if (!heap) return;
        std::lock_guard<std::mutex> g(heaps->lock);
        Heaps::Held& held = heaps->taken[heap];
        held.taken += size;
        held.pool = pool;
    }
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void** out) override {
        if (!out) return E_POINTER;
        if (!IsEqualIID(riid, __uuidof(IUnknown))) {
            *out = nullptr;
            return E_NOINTERFACE;
        }
        *out = static_cast<IUnknown*>(this);
        AddRef();
        return S_OK;
    }
    ULONG STDMETHODCALLTYPE AddRef() override { return ++refs; }
    ULONG STDMETHODCALLTYPE Release() override {
        const ULONG left = --refs;
        if (left != 0) return left;
        if (heap) {
            std::lock_guard<std::mutex> g(heaps->lock);
            auto it = heaps->taken.find(heap);
            if (it != heaps->taken.end()) {
                it->second.taken -= (std::min)(it->second.taken, size);
                if (it->second.taken == 0) heaps->taken.erase(it);
            }
        }
        allocation->Release();
        delete this;
        return 0;
    }
};

// The piece holding `allocation`; none where there is no memory for it, and the allocation is then
// given back.
static Piece* piece_for(Heaps* heaps, D3D12MA::Allocation* allocation, int pool) noexcept {
    try {
        return new Piece(heaps, allocation, pool);
    } catch (...) {
        allocation->Release();
        return nullptr;
    }
}

// The piece `texture` holds, with a reference; none for a texture not placed here.
static Piece* piece_of(ID3D12Resource* texture) {
    IUnknown* held = nullptr;
    UINT size = sizeof(held);
    if (FAILED(texture->GetPrivateData(PIECE, &size, &held)) || size != sizeof(held) || !held) return nullptr;
    return static_cast<Piece*>(held);
}

// A texture of `desc` in `state` at `piece`, which it holds from then on; the piece is given back
// where the texture cannot be made. `clear`: a target's optimized clear value (null: none).
static HRESULT made_at(ID3D12Device* device, Piece* piece, const D3D12_RESOURCE_DESC* desc, D3D12_RESOURCE_STATES state,
                       ID3D12Resource** texture, const D3D12_CLEAR_VALUE* clear = nullptr) {
    HRESULT hr = device->CreatePlacedResource(piece->heap, piece->allocation->GetOffset(), desc, state, clear,
                                              IID_PPV_ARGS(texture));
    if (SUCCEEDED(hr)) hr = (*texture)->SetPrivateDataInterface(PIECE, piece);
    // The texture holds the piece now; where it does not, this gives the piece back.
    piece->Release();
    if (FAILED(hr) && *texture) {
        (*texture)->Release();
        *texture = nullptr;
    }
    return hr;
}

// The bounds of the segregated pools [0], [3] and [4] (vodka ed07de8, 2026-12-10).
static const UINT64 MEDIUM_MOST = 1ULL << 20;
static const UINT64 LARGE_MOST = 4ULL << 20;
static const UINT64 XLARGE_MOST = 16ULL << 20;
// Heaps of this or less: vodka's compact size, where a texture up to the heap's size stays pooled.
static const UINT64 COMPACT_BLOCK = 32ULL << 20;

// `CMAC_TLSF_FAST_FAIL` (default on): a heap with no piece large enough refuses at once instead of
// walking every free piece (D3D12MemAlloc.cpp, `cmac:`). Set by `cmac_gpu::texheap` before the
// allocator is made, and by its tests. From LarpCity (larpcity/larp, GPL-3.0) #3700 1b7272e6
// (2026-12-12, round 8); the switch is ours.
namespace D3D12MA { extern std::atomic<int> g_CmacTlsfFastFail; }
extern "C" void cmac_d3d12ma_set_tlsf_fast_fail(int on) {
    D3D12MA::g_CmacTlsfFastFail.store(on ? 1 : 0, std::memory_order_relaxed);
}

// The residency priority of a targets' heap of `bytes`: `D3D12_RESIDENCY_PRIORITY_HIGH`, and with `way` 2
// its size in steps of 10 MB added as Windows adds it for committed targets, below which it would leave a
// full card first otherwise (`CMAC_RESIDENCY_AS_WINDOWS`; Darner 67f13888, 2026-12-25).
static D3D12_RESIDENCY_PRIORITY target_rank(int way, UINT64 bytes) {
    const UINT64 steps = way == 2 ? bytes / 10000000 : 0;
    return static_cast<D3D12_RESIDENCY_PRIORITY>(D3D12_RESIDENCY_PRIORITY_HIGH | static_cast<int>(steps > 0xFFFF ? 0xFFFF : steps));
}

// Sets `heap` (null: nothing) of `bytes` at `target_rank` where the device has
// `ID3D12Device1` (LarpCity #3288 cfd3e7c4, 2026-12-12, round 8).
static void set_target_priority(ID3D12Device* device, ID3D12Heap* heap, int way, UINT64 bytes) {
    if (!heap) return;
#ifdef __ID3D12Device1_INTERFACE_DEFINED__
    ID3D12Device1* device1 = nullptr;
    if (SUCCEEDED(device->QueryInterface(IID_PPV_ARGS(&device1)))) {
        ID3D12Pageable* pageable = heap;
        const D3D12_RESIDENCY_PRIORITY priority = target_rank(way, bytes);
        device1->SetResidencyPriority(1, &pageable, &priority);
        device1->Release();
    }
#else
    (void)device;
    (void)way;
    (void)bytes;
#endif
}

static D3D12_HEAP_FLAGS holds(int target) {
    return target ? D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES : D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES;
}

// The allocator and its pools of heaps of `block` bytes (`segregated`: of the sizes above;
// `tight`: tight alignment where the device has it, MiniXS f3e870a, 2026-12-10). With
// `target_priority` the targets' pool ([1]) and a target's heap of its own are made at
// `D3D12_RESIDENCY_PRIORITY_HIGH`, as the committed render targets are, and the pools of textures
// that are no targets stay at the default, so the system moves streamed textures out before the
// targets a frame draws into (`CMAC_RESIDENCY_PLACED_HEAPS=1`, off by default; from LarpCity
// (larpcity/larp, GPL-3.0) #3288 cfd3e7c4, by AndyRCC, 2026-12-12, round 8).
extern "C" HRESULT cmac_d3d12ma_create(ID3D12Device* device, IDXGIAdapter* adapter, UINT64 block, int segregated,
                                       int tight, int target_priority, Heaps** heaps) {
    *heaps = nullptr;
    D3D12MA::ALLOCATOR_DESC desc = {};
    desc.pDevice = device;
    desc.pAdapter = adapter;
    // A heap is not zeroed at its making: a piece holds what the texture before it held anyway.
    desc.Flags = D3D12MA::ALLOCATOR_FLAG_DEFAULT_POOLS_NOT_ZEROED;
    // (Made first: its lock and its map stay where they are, 2026-12-25.)
    Heaps* const all = new (std::nothrow) Heaps{};
    if (!all) return E_OUTOFMEMORY;
    Heaps& made = *all;
    made.block = block;
    made.segregated = segregated;
    made.tight = tight && tight_alignment_supported(device);
    made.target_priority = target_priority;
    // (vodka ed07de8, 2026-12-10: the smaller pools' heaps are a quarter and a half of the largest,
    // where that is 16 MiB or more.)
    const UINT64 tiny = block >= (16ULL << 20) ? block / 4 : block;
    const UINT64 medium = block >= (16ULL << 20) ? block / 2 : block;
    const UINT64 sizes[5] = { medium, block, tiny, medium, block };
    const int count = segregated ? 5 : 3;
    HRESULT hr = D3D12MA::CreateAllocator(&desc, &made.allocator);
    for (int i = 0; SUCCEEDED(hr) && i < count; ++i) {
        D3D12MA::POOL_DESC pool = {};
        if (segregated) pool.Flags = D3D12MA_RECOMMENDED_POOL_FLAGS;
        pool.HeapProperties.Type = D3D12_HEAP_TYPE_DEFAULT;
        pool.HeapFlags = holds(i == 1) | D3D12MA_RECOMMENDED_HEAP_FLAGS;
        pool.BlockSize = segregated ? sizes[i] : block;
        made.sizes[i] = pool.BlockSize;
        // (LarpCity #3288, 2026-12-12, round 8: the targets' pool at the targets' priority.)
        if (target_priority && i == 1) pool.ResidencyPriority = target_rank(target_priority, pool.BlockSize);
        hr = made.allocator->CreatePool(&pool, &made.pools[i]);
    }
    if (FAILED(hr)) {
        for (D3D12MA::Pool* pool : made.pools)
            if (pool) pool->Release();
        if (made.allocator) made.allocator->Release();
        delete all;
        return hr;
    }
    *heaps = all;
    return S_OK;
}

// The most a texture takes at the default alignment for the small alignment to be asked for it.
// The host allows 4 KiB for a texture whose most detailed level is 64 KiB at most, and such a
// texture with all its levels takes under 128 KiB; the device says whether one asked is allowed.
static const UINT64 SMALL_MOST = 128 << 10;

// DirectX-Headers exposes the COM return buffer explicitly on Windows GNU.
static D3D12_RESOURCE_ALLOCATION_INFO allocation_info(ID3D12Device* device, const D3D12_RESOURCE_DESC* desc) {
#if defined(_MSC_VER) || !defined(_WIN32)
    return device->GetResourceAllocationInfo(0, 1, desc);
#else
    D3D12_RESOURCE_ALLOCATION_INFO info;
    return *device->GetResourceAllocationInfo(&info, 0, 1, desc);
#endif
}

// What `desc` takes placed on 4 KiB, where that is allowed and is less than `whole` (what it takes
// at the default alignment): `desc` then names that alignment, as the placed texture's description
// must. Not for a target (the host allows those only the default) nor a texture of several samples.
// A host that cannot place on 4 KiB answers with the default alignment, with a size made larger so
// that it can align the texture itself (vkd3d-proton, where the driver wants more), or with no
// size: each leaves `desc` as it was.
static bool on_4k(ID3D12Device* device, D3D12_RESOURCE_DESC* desc, D3D12_RESOURCE_ALLOCATION_INFO* whole) {
    if (whole->SizeInBytes > SMALL_MOST || desc->Alignment != 0 || desc->SampleDesc.Count != 1 ||
        desc->Layout != D3D12_TEXTURE_LAYOUT_UNKNOWN || desc->Dimension == D3D12_RESOURCE_DIMENSION_BUFFER ||
        (desc->Flags & (D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL)))
        return false;
    desc->Alignment = D3D12_SMALL_RESOURCE_PLACEMENT_ALIGNMENT;
    const D3D12_RESOURCE_ALLOCATION_INFO on = allocation_info(device, desc);
    if (on.SizeInBytes != UINT64_MAX && on.Alignment == D3D12_SMALL_RESOURCE_PLACEMENT_ALIGNMENT &&
        on.SizeInBytes < whole->SizeInBytes) {
        *whole = on;
        return true;
    }
    desc->Alignment = 0;
    return false;
}

// From MiniXS f3e870a (VictoryX-dev/Revive 2b176f0, 4087b70), 2026-12-10: what `asked` takes with
// tight alignment, where the device answers for it, it fits a pool's heap (`block`) and it is less
// than `best` (what it takes at the default alignment, or on 4 KiB): `desc` is then `asked` with the
// flag, as the placed texture's description must be, and `best` its size and alignment. Not for a
// target, a texture of several samples, a cross-adapter one or one in a 64 KiB swizzle layout. A
// runtime that does not know the flag answers with no size: `desc` and `best` stay as they were.
static bool on_tight(ID3D12Device* device, const D3D12_RESOURCE_DESC* asked, UINT64 block, D3D12_RESOURCE_DESC* desc,
                     D3D12_RESOURCE_ALLOCATION_INFO* best) {
    if (asked->Alignment != 0 || asked->SampleDesc.Count != 1 || asked->Dimension == D3D12_RESOURCE_DIMENSION_BUFFER ||
        (asked->Flags & (D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL |
                         D3D12_RESOURCE_FLAG_ALLOW_CROSS_ADAPTER)) != 0 ||
        asked->Layout == D3D12_TEXTURE_LAYOUT_64KB_UNDEFINED_SWIZZLE ||
        asked->Layout == D3D12_TEXTURE_LAYOUT_64KB_STANDARD_SWIZZLE)
        return false;
    D3D12_RESOURCE_DESC with = *asked;
    with.Flags = static_cast<D3D12_RESOURCE_FLAGS>(with.Flags | TIGHT_ALIGNMENT_FLAG);
    const D3D12_RESOURCE_ALLOCATION_INFO tight = allocation_info(device, &with);
    if (tight.SizeInBytes != UINT64_MAX && tight.SizeInBytes > 0 && tight.SizeInBytes <= block &&
        (tight.SizeInBytes % 4) == 0 && tight.Alignment > 0 && (tight.Alignment & (tight.Alignment - 1)) == 0 &&
        tight.SizeInBytes < best->SizeInBytes) {
        *desc = with;
        *best = tight;
        return true;
    }
    return false;
}

// A texture of `desc` in `state`, placed in a piece of `info`'s size and alignment (what the device
// answered for `desc`) of a heap, of the pool of the textures on 4 KiB with `on_small`; `how` as
// `cmac_d3d12ma_texture`'s, without the 4.
static HRESULT place(Heaps* heaps, ID3D12Device* device, const D3D12_RESOURCE_DESC* desc,
                     const D3D12_RESOURCE_ALLOCATION_INFO* info, bool on_small, D3D12_RESOURCE_STATES state, BOOL grow,
                     ID3D12Resource** texture, UINT32* how, const D3D12_CLEAR_VALUE* clear) {
    *texture = nullptr;
    *how = 0;
    const int target = (desc->Flags & (D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL)) != 0;
    D3D12MA::Allocation* allocation = nullptr;
    int pool = -1;
    HRESULT hr;
    // (Segregated, vodka ed07de8, 2026-12-10: with heaps over 32 MiB a texture over 16 MiB that is no
    // target, and any texture of several samples, gets a heap of its own.)
    const UINT64 own_over =
        !heaps->segregated || target || heaps->block <= COMPACT_BLOCK ? heaps->block : XLARGE_MOST;
    if (info->SizeInBytes > own_over || (heaps->segregated && desc->SampleDesc.Count > 1)) {
        D3D12MA::ALLOCATION_DESC own = {};
        own.HeapType = D3D12_HEAP_TYPE_DEFAULT;
        own.ExtraHeapFlags = holds(target);
        own.Flags = D3D12MA::ALLOCATION_FLAG_COMMITTED;
        hr = heaps->allocator->AllocateMemory(&own, info, &allocation);
        // A target's heap of its own at the targets' priority: the allocator sets none for an
        // allocation of its default pools (LarpCity #3288 cfd3e7c4, 2026-12-12, round 8). Its
        // `AllocateMemory` makes a heap here (`GetHeap`), not a resource; a failure only leaves the
        // default priority.
        if (SUCCEEDED(hr) && allocation && target && heaps->target_priority) set_target_priority(device, allocation->GetHeap(), heaps->target_priority, allocation->GetSize());
        *how = 2;
    } else {
        pool = on_small ? 2 : target;
        // (Segregated, vodka ed07de8, 2026-12-10: no targets by size, the best fit taken.)
        D3D12MA::ALLOCATION_FLAGS strategy = D3D12MA::ALLOCATION_FLAG_NONE;
        if (heaps->segregated) {
            if (!target && !on_small)
                pool = info->SizeInBytes <= MEDIUM_MOST ? 0 : info->SizeInBytes <= LARGE_MOST ? 3 : 4;
            strategy = D3D12MA::ALLOCATION_FLAG_STRATEGY_MIN_MEMORY;
        }
        D3D12MA::ALLOCATION_DESC in = {};
        in.CustomPool = heaps->pools[pool];
        in.Flags = grow ? strategy : (D3D12MA::ALLOCATION_FLAGS)(strategy | D3D12MA::ALLOCATION_FLAG_NEVER_ALLOCATE);
        hr = heaps->allocator->AllocateMemory(&in, info, &allocation);
        if (FAILED(hr) && !grow) {
            in.Flags = strategy;
            hr = heaps->allocator->AllocateMemory(&in, info, &allocation);
            *how = 1;
        }
    }
    if (FAILED(hr)) return hr;
    Piece* const piece = piece_for(heaps, allocation, pool);
    if (!piece) return E_OUTOFMEMORY;
    return made_at(device, piece, desc, state, texture, clear);
}

// A texture of `asked` in `state`, placed in a piece of a heap; `bytes` is the piece's size. With
// `grow` its pool may make a heap for it; without, it is placed in the heaps there are, and only
// where none has room is a heap made all the same (`how` 1: the texture is needed). A texture
// larger than a heap gets a heap of its own (`how` 2). `how` has 4 added for a texture placed on
// 4 KiB, and `saved` is what that took less than the default alignment would have. A texture the
// device said it places on 4 KiB and then does not is placed at the default alignment. With tight
// alignment (`heaps->tight`; MiniXS f3e870a, 2026-12-10) a texture it makes smaller still is placed
// so, counted with those on 4 KiB (`how` has the 4, `saved` what it took less), in the pool of the
// small ones only where it is one of them (128 KiB or less), else in the pool its size has; refused
// there, it is placed at the default alignment like the others.
extern "C" HRESULT cmac_d3d12ma_texture(Heaps* heaps, ID3D12Device* device, const D3D12_RESOURCE_DESC* asked,
                                           D3D12_RESOURCE_STATES state, BOOL grow, ID3D12Resource** texture,
                                           UINT64* bytes, UINT32* how, UINT64* saved,
                                           const D3D12_CLEAR_VALUE* clear) {
    *texture = nullptr;
    *how = 0;
    *saved = 0;
    D3D12_RESOURCE_DESC desc = *asked;
    const D3D12_RESOURCE_ALLOCATION_INFO whole = allocation_info(device, &desc);
    if (whole.SizeInBytes == UINT64_MAX) return E_INVALIDARG;
    D3D12_RESOURCE_ALLOCATION_INFO info = whole;
    bool smaller = on_4k(device, &desc, &info);
    bool on_small = smaller;
    if (heaps->tight && on_tight(device, asked, heaps->block, &desc, &info)) {
        smaller = true;
        on_small = info.SizeInBytes <= SMALL_MOST;
    }
    if (smaller) {
        *bytes = info.SizeInBytes;
        if (SUCCEEDED(place(heaps, device, &desc, &info, on_small, state, grow, texture, how, clear))) {
            *how += 4;
            *saved = whole.SizeInBytes - info.SizeInBytes;
            return S_OK;
        }
        // (The whole description again: it may carry the tight flag now, not only the alignment.)
        desc = *asked;
    }
    *bytes = whole.SizeInBytes;
    return place(heaps, device, &desc, &whole, false, state, grow, texture, how, clear);
}

// Whether tight alignment was asked for and the device has it (MiniXS f3e870a, 2026-12-10).
extern "C" BOOL cmac_d3d12ma_tight(Heaps* heaps) {
    return heaps && heaps->tight ? 1 : 0;
}

// The bytes of the allocator's heaps of the card's own memory, and those of them in pieces taken (the
// allocator's own counts; no pass over its heaps).
extern "C" void cmac_d3d12ma_bytes(Heaps* heaps, UINT64* all, UINT64* taken) {
    D3D12MA::Budget own = {};
    heaps->allocator->GetBudget(&own, nullptr);
    *all = own.Stats.BlockBytes;
    *taken = own.Stats.AllocationBytes;
}

// The pools' heaps: their count and bytes (a pass over them, for a line said now and then). What
// `cmac_d3d12ma_bytes` counts beyond these bytes is in heaps of one texture.
extern "C" void cmac_d3d12ma_blocks(Heaps* heaps, UINT64* count, UINT64* bytes) {
    *count = 0;
    *bytes = 0;
    for (D3D12MA::Pool* pool : heaps->pools) {
        // (Two of the five are none when not segregated: vodka ed07de8, 2026-12-10.)
        if (!pool) continue;
        D3D12MA::Statistics s = {};
        pool->GetStatistics(&s);
        *count += s.BlockCount;
        *bytes += s.BlockBytes;
    }
}

// The heap `texture`'s piece lies in, as a number; 0: a heap of its own, a target's, or not placed
// here (Darner bfa34126, 2026-12-25, as the two below).
extern "C" UINT64 cmac_d3d12ma_heap_of(ID3D12Resource* texture) {
    Piece* piece = piece_of(texture);
    if (!piece) return 0;
    const UINT64 heap = moves(piece->pool) ? reinterpret_cast<UINT64>(piece->heap) : 0;
    piece->Release();
    return heap;
}

// The heap `texture`'s piece lies in, of whichever pool or its own, with a reference; null: not placed here.
extern "C" ID3D12Heap* cmac_d3d12ma_heap_held(ID3D12Resource* texture) {
    Piece* piece = piece_of(texture);
    if (!piece) return nullptr;
    ID3D12Heap* const heap = piece->heap;
    if (heap) heap->AddRef();
    piece->Release();
    return heap;
}

// The heaps with something placed in them, each with a reference: at most `cap`, in `held`. How many.
// (A heap leaves `taken` before it can go: `Piece::Release`.)
extern "C" UINT64 cmac_d3d12ma_heaps_held(Heaps* heaps, ID3D12Heap** held, UINT64 cap) {
    std::lock_guard<std::mutex> g(heaps->lock);
    UINT64 count = 0;
    for (const auto& [heap, in] : heaps->taken) {
        if (count == cap) break;
        if (!heap) continue;
        heap->AddRef();
        held[count++] = heap;
    }
    return count;
}

// The heaps that hold at most `most` thousandths of their size, least full first, at most `cap` of
// them: those of a pool whose other heaps have room (`free`, the bytes of all such room).
extern "C" void cmac_d3d12ma_sparse(Heaps* heaps, UINT64 most, UINT64* sparse, UINT64 cap, UINT64* count, UINT64* free) {
    *count = 0;
    *free = 0;
    try {
        struct Found {
            // How full, in thousandths, then the bytes: heaps of several sizes side by side (ours).
            UINT64 milli, taken, heap;
            int pool;
        };
        std::vector<Found> found;
        UINT64 room[5] = {};
        {
            std::lock_guard<std::mutex> g(heaps->lock);
            for (const auto& [heap, held] : heaps->taken) {
                const UINT64 size = held.pool >= 0 && held.pool < 5 ? heaps->sizes[held.pool] : 0;
                if (!moves(held.pool) || size == 0) continue;
                if (held.taken * 1000 <= size * most)
                    found.push_back({held.taken * 1000 / size, held.taken, reinterpret_cast<UINT64>(heap), held.pool});
                else
                    room[held.pool] += size - (std::min)(held.taken, size);
            }
        }
        std::sort(found.begin(), found.end(), [](const Found& a, const Found& b) {
            if (a.milli != b.milli) return a.milli < b.milli;
            return a.taken != b.taken ? a.taken < b.taken : a.heap < b.heap;
        });
        for (int i = 0; i < 5; ++i) *free += room[i];
        for (const Found& f : found)
            if (room[f.pool] != 0 && *count < cap) sparse[(*count)++] = f.heap;
    } catch (...) {
        *count = 0;
        *free = 0;
    }
}

// A texture like `old` (its description and pool) in `state`, in the free space of a heap there is
// that holds more than `old`'s: no heap is made for it. `old` is left as it is. E_FAIL: no such place.
extern "C" HRESULT cmac_d3d12ma_relocate(Heaps* heaps, ID3D12Device* device, ID3D12Resource* old,
                                         D3D12_RESOURCE_STATES state, ID3D12Resource** texture, UINT64* bytes) {
    *texture = nullptr;
    *bytes = 0;
    Piece* from = piece_of(old);
    if (!from) return E_FAIL;
    const int pool = from->pool;
    ID3D12Heap* const old_heap = from->heap;
    from->Release();
    if (!moves(pool)) return E_FAIL;
#if defined(_MSC_VER) || !defined(_WIN32)
    const D3D12_RESOURCE_DESC desc = old->GetDesc();
#else
    D3D12_RESOURCE_DESC desc;
    old->GetDesc(&desc);
#endif
    const D3D12_RESOURCE_ALLOCATION_INFO info = allocation_info(device, &desc);
    if (info.SizeInBytes == UINT64_MAX || info.SizeInBytes == 0) return E_FAIL;
    D3D12MA::ALLOCATION_DESC in = {};
    in.CustomPool = heaps->pools[pool];
    // (The best fit where the pools are by size, as `place` takes it.)
    in.Flags = heaps->segregated
                   ? (D3D12MA::ALLOCATION_FLAGS)(D3D12MA::ALLOCATION_FLAG_STRATEGY_MIN_MEMORY | D3D12MA::ALLOCATION_FLAG_NEVER_ALLOCATE)
                   : D3D12MA::ALLOCATION_FLAG_NEVER_ALLOCATE;
    D3D12MA::Allocation* allocation = nullptr;
    const HRESULT hr = heaps->allocator->AllocateMemory(&in, &info, &allocation);
    if (FAILED(hr)) return hr;
    bool fuller = false;
    if (allocation->GetHeap() != old_heap) {
        std::lock_guard<std::mutex> g(heaps->lock);
        const auto there = heaps->taken.find(allocation->GetHeap());
        const auto here = heaps->taken.find(old_heap);
        fuller = there != heaps->taken.end() && here != heaps->taken.end() && there->second.taken > here->second.taken;
    }
    if (!fuller) {
        allocation->Release();
        return E_FAIL;
    }
    const UINT64 size = allocation->GetSize();
    Piece* const piece = piece_for(heaps, allocation, pool);
    if (!piece) return E_OUTOFMEMORY;
    const HRESULT placed = made_at(device, piece, &desc, state, texture);
    if (SUCCEEDED(placed)) *bytes = size;
    return placed;
}

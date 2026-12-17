// 2026-12-15: in the two GI passes, six reads of the same descriptor lists
// compete with the first texture and constant reads of every wave. CMAC's
// draw/gi.rs supplies those exact words in unused b0 lanes once per bind.
// The two CBV words can encode byte offsets and must keep all 32 bits.
// The four SRV indices use at most 21 bits even on the wider view heap.
// Leave ud[1].xyz to the table bases and the split dispatch's group base.
// 2026-12-15: the V2 translucent pass uses the same packing, with its
// bent normal descriptor in the auxiliary field (slot 100 in table 0).
#if defined(CMAC_GI_SLOTS_V1) || defined(CMAC_GI_SLOTS_V2)
uint gi_word_at(uint table_base, uint offset, uint word)
{
    // Uniform across the dispatch. Never fetch the fallback list eagerly.
    [branch] if ((ud[1].w & 0x80000000u) != 0u)
        return word;
    return table_word_at(table_base, offset);
}
#define GI_MAIN(base, off)     gi_word_at(base, off, ud[0].x)
#define GI_TILE(base, off)     gi_word_at(base, off, ud[0].y)
#define GI_DEPTH(base, off)    gi_word_at(base, off, ud[0].z & 0x1fffffu)
#define GI_MATERIAL(base, off) gi_word_at(base, off, ud[0].w & 0x1fffffu)
#define GI_MASK(base, off)     gi_word_at(base, off, (ud[0].z >> 21u) | ((ud[0].w >> 21u) << 11u))
#define GI_AUX(base, off)      gi_word_at(base, off, ud[1].w & 0x1fffffu)
#else
// Ordinary builds retain each original list load at its original use site.
#define GI_MAIN(base, off)     table_word_at(base, off)
#define GI_TILE(base, off)     table_word_at(base, off)
#define GI_DEPTH(base, off)    table_word_at(base, off)
#define GI_MATERIAL(base, off) table_word_at(base, off)
#define GI_MASK(base, off)     table_word_at(base, off)
#define GI_AUX(base, off)      table_word_at(base, off)
#endif

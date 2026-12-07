//! What the translator's ray-query lifting (`crate::emit::sites`, Stage 3
//! phase 7, `MUD_RT_LIFT` on the host side) needs of the IR: a program
//! rebuilt after its blocks are edited, and the IR instruction of one
//! machine instruction. A child module of [`super`] (`crate::ir`), so it
//! uses the IR's own linking and renaming. Ported from larp
//! (`larp_shader::ir::{rebuilt, inst_of}`, GPL-3.0-or-later). Nothing else
//! calls it: an ordinary translation never reaches it.

use super::{Block, Inst, Program, Reg, Value, link, rename, split_irreducible};
use crate::ShaderError;
use crate::gfx10::Instruction;

/// A value not set yet (the IR's own placeholder): a register read or
/// written by an instruction [`rebuilt`] names anew.
pub(crate) const UNSET: Value = super::NONE;

/// `p` with its blocks changed by `edit` (`crate::emit::sites`), in SSA form
/// anew: `edit` sees the blocks without phis, their instructions' registers as
/// before (the values are renamed afterwards) and may change instructions and
/// exits; the predecessors are recomputed.
pub(crate) fn rebuilt(
    p: &Program,
    edit: impl FnOnce(&mut Vec<Block>) -> Result<(), &'static str>,
) -> Result<Program, ShaderError> {
    let mut blocks = p.blocks.clone();
    for block in &mut blocks {
        block.phis.clear();
    }
    edit(&mut blocks).map_err(|what| ShaderError::Unsupported { offset: 0, what })?;
    link(&mut blocks);
    split_irreducible(&mut blocks)?;
    Ok(rename(blocks, p.wave64, p.vgprs))
}

/// The IR instruction of `machine`, as [`super::build`] makes it (values
/// unset); `None` if the IR drops it.
pub(crate) fn inst_of(machine: Instruction, wave64: bool, vgprs: u16) -> Result<Option<Inst>, ShaderError> {
    let lanes = 1 + u8::from(wave64);
    let name = machine.name().ok_or(ShaderError::Unsupported {
        offset: machine.offset,
        what: "unknown opcode",
    })?;
    let fields = machine.fields(wave64);
    let Some((mut reads, writes)) = super::effects(&machine, &fields, name, lanes, vgprs)? else {
        return Ok(None);
    };
    for w in writes.iter().filter(|w| matches!(w, Reg::V(_))) {
        if !reads.contains(w) {
            reads.push(*w);
        }
    }
    let unset = |regs: Vec<Reg>| regs.into_iter().map(|r| (r, UNSET)).collect();
    Ok(Some(Inst {
        machine,
        fields,
        reads: unset(reads),
        writes: unset(writes),
    }))
}

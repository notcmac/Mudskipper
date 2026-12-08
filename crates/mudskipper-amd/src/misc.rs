//! Query heaps and command signatures (spec: `docs/amd-engine/abi-device.md`
//! sections 7 and 8): small objects that only keep their descriptions.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use crate::object::{self, COMMAND_SIGNATURE, E_INVALIDARG, HRESULT, Iid, Object, QUERY_HEAP, Table, This, guid};

const QUERY_HEAP_IID: Iid = guid(0x0d9658ae, 0xed45, 0x469e, [0xa6, 0x1d, 0x97, 0x0e, 0xc5, 0x83, 0xca, 0xb4]);
const SIGNATURE_IID: Iid = guid(0xc36a797c, 0xec80, 0x4f0a, [0x89, 0x85, 0xa7, 0xb2, 0x47, 0x50, 0x82, 0xd1]);

fn with_pageable(iid: Iid) -> [Iid; 4] {
    let p = crate::ids::PAGEABLE_IIDS;
    [iid, p[0], p[1], p[2]]
}

/// Kind (0 occlusion, 1 binary occlusion, 2 timestamp, ...), count, nodes.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct QueryDesc {
    pub(crate) kind: u32,
    pub(crate) count: u32,
    pub(crate) nodes: u32,
}

#[repr(C)]
pub(crate) struct QueryHeap {
    object: Object,
    pub(crate) desc: QueryDesc,
}

/// Device 0x138. Queries are answered, not measured: no memory of its own.
pub(crate) extern "system" fn create_query_heap(_: This, desc: *const QueryDesc, iid: *const Iid, out: *mut This) -> HRESULT {
    // SAFETY: the title passes its description (null is tolerated).
    let Some(&desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    let heap = Box::new(QueryHeap { object: Object::new(&QUERY_FUNCTIONS), desc });
    object::hand_out(QUERY_HEAP, heap, iid, &with_pageable(QUERY_HEAP_IID), out)
}

extern "system" fn query_query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    object::answer(QUERY_HEAP, iid, object::is(iid, &with_pageable(QUERY_HEAP_IID)).then_some(this), out)
}

extern "system" fn query_release(this: This) -> u32 {
    object::release_boxed::<QueryHeap>(this)
}

static QUERY_FUNCTIONS: Table<24> = Table({
    let mut f = object::d3d12_object(object::missing_table::<QUERY_HEAP, 24>());
    f[0] = query_query as *const ();
    f[2] = query_release as *const ();
    f[7] = object::parent_device as *const ();
    f
});

/// PC's command signature description: stride, count, arguments, nodes.
#[repr(C)]
pub(crate) struct SignatureDesc {
    stride: u32,
    count: u32,
    arguments: *const [u32; 4],
    nodes: u32,
}

#[repr(C)]
pub(crate) struct Signature {
    object: Object,
    pub(crate) stride: u32,
    /// Each argument: type, then up to three fields. Copied: the title
    /// reuses the memory, and ExecuteIndirect reads it long after.
    pub(crate) arguments: Vec<[u32; 4]>,
}

/// Device 0x148; the root signature is not used.
pub(crate) extern "system" fn create_command_signature(_: This, desc: *const SignatureDesc, _root: This, iid: *const Iid, out: *mut This) -> HRESULT {
    // SAFETY: the title passes its description (null is tolerated).
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    if desc.count > 0 && desc.arguments.is_null() {
        return E_INVALIDARG;
    }
    let arguments = if desc.count == 0 {
        Vec::new()
    } else {
        // SAFETY: `count` arguments.
        unsafe { std::slice::from_raw_parts(desc.arguments, desc.count as usize) }.to_vec()
    };
    let signature = Box::new(Signature { object: Object::new(&SIGNATURE_FUNCTIONS), stride: desc.stride, arguments });
    object::hand_out(COMMAND_SIGNATURE, signature, iid, &with_pageable(SIGNATURE_IID), out)
}

extern "system" fn signature_query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    object::answer(COMMAND_SIGNATURE, iid, object::is(iid, &with_pageable(SIGNATURE_IID)).then_some(this), out)
}

extern "system" fn signature_release(this: This) -> u32 {
    object::release_boxed::<Signature>(this)
}

static SIGNATURE_FUNCTIONS: Table<24> = Table({
    let mut f = object::d3d12_object(object::missing_table::<COMMAND_SIGNATURE, 24>());
    f[0] = signature_query as *const ();
    f[2] = signature_release as *const ();
    f[7] = object::parent_device as *const ();
    f
});

#[cfg(test)]
mod tests {
    use super::*;
    use crate::object::{E_POINTER, S_OK};

    #[test]
    fn a_null_description_fails_before_the_probe() {
        let mut out: This = std::ptr::null();
        assert_eq!(create_query_heap(std::ptr::null(), std::ptr::null(), &QUERY_HEAP_IID, std::ptr::null_mut()), E_INVALIDARG);
        let desc = QueryDesc { kind: 2, count: 8, nodes: 1 };
        assert_eq!(create_query_heap(std::ptr::null(), &desc, &QUERY_HEAP_IID, &mut out), S_OK);
        assert_eq!(query_query(out, &QUERY_HEAP_IID, std::ptr::null_mut()), E_POINTER);
        query_release(out);
    }

    #[test]
    fn signature_arguments_are_copied() {
        // On the heap, as the title's are, and changed after the call.
        #[allow(clippy::useless_vec)]
        let mut args = vec![[1u32, 0, 0, 0]];
        let desc = SignatureDesc { stride: 16, count: 1, arguments: args.as_ptr(), nodes: 1 };
        let mut out: This = std::ptr::null();
        assert_eq!(create_command_signature(std::ptr::null(), &desc, std::ptr::null(), &SIGNATURE_IID, &mut out), S_OK);
        args[0][0] = 9;
        // SAFETY: our signature.
        assert_eq!(unsafe { &*out.cast::<Signature>() }.arguments, [[1, 0, 0, 0]]);
        signature_release(out);
    }
}

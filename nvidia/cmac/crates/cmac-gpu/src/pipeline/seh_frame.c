/* A structured exception handling frame for `seh.rs` (`CMAC_COMPILER_SEH`), written for this
 * tree on 2026-12-28 from Microsoft's documentation of `__try`/`__except`, exception filters,
 * `GetExceptionCode`, `GetExceptionInformation` and `EXCEPTION_RECORD`.
 *
 * Rust has no way to catch a Windows structured exception, so the frame is C: MSVC's
 * `__try`/`__except` (plain C, so no C++ exception handling model is involved). The body runs
 * one Rust callback; the filter decides, in the search pass, whether a fault raised under it is
 * one of the kinds a crashing shader compiler raises. Only then does the system unwind to this
 * frame; any other exception (a breakpoint, a stack overflow, a Rust panic) is left to search on,
 * exactly as if the frame were not there. */
#include <stdint.h>
#include <windows.h>

/* What the Rust side reads back (`seh.rs`, `Fault`): kept in step with it field by field. */
typedef struct cmac_seh_fault {
    uint32_t code;            /* ExceptionCode */
    uint32_t has_access;      /* 1: an access violation or in-page error with its two words */
    uint64_t at;              /* ExceptionAddress: the instruction that faulted */
    uint64_t access_kind;     /* ExceptionInformation[0]: 0 read, 1 write, 8 execute (DEP) */
    uint64_t access_address;  /* ExceptionInformation[1]: the address it tried */
} cmac_seh_fault;

typedef void (*cmac_seh_body)(void *);
typedef int (*cmac_seh_is_panic)(void);

/* The code MSVC's `throw` raises (and Rust's panics on this target, which take the same path). */
#define CMAC_SEH_CXX_THROW 0xE06D7363u

static int cmac_seh_taken(DWORD code, cmac_seh_is_panic is_panic) {
    switch (code) {
    case EXCEPTION_ACCESS_VIOLATION:
    case EXCEPTION_IN_PAGE_ERROR:
    case EXCEPTION_ILLEGAL_INSTRUCTION:
    case EXCEPTION_PRIV_INSTRUCTION:
    case EXCEPTION_INT_DIVIDE_BY_ZERO:
    case EXCEPTION_ARRAY_BOUNDS_EXCEEDED:
    case EXCEPTION_DATATYPE_MISALIGNMENT:
        return 1;
    case CMAC_SEH_CXX_THROW:
        /* A C++ exception the driver let escape; not a panic of our own Rust code, which must
         * unwind to where it would have gone without this frame. */
        return !(is_panic && is_panic());
    default:
        return 0;
    }
}

/* The filter: runs in the search pass, before any frame is unwound. Records what it takes. */
static int cmac_seh_filter(EXCEPTION_POINTERS *info, cmac_seh_is_panic is_panic, cmac_seh_fault *out) {
    const EXCEPTION_RECORD *rec = info ? info->ExceptionRecord : NULL;
    if (rec == NULL || !cmac_seh_taken(rec->ExceptionCode, is_panic)) {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    if (out != NULL) {
        out->code = (uint32_t)rec->ExceptionCode;
        out->at = (uint64_t)(uintptr_t)rec->ExceptionAddress;
        out->has_access = 0;
        out->access_kind = 0;
        out->access_address = 0;
        if ((rec->ExceptionCode == EXCEPTION_ACCESS_VIOLATION || rec->ExceptionCode == EXCEPTION_IN_PAGE_ERROR)
            && rec->NumberParameters >= 2) {
            out->has_access = 1;
            out->access_kind = (uint64_t)rec->ExceptionInformation[0];
            out->access_address = (uint64_t)rec->ExceptionInformation[1];
        }
    }
    return EXCEPTION_EXECUTE_HANDLER;
}

/* Runs `body(arg)`. 0: it returned. 1: a fault of a taken kind was raised under it; `*out` says
 * which, and the frames between here and the fault were unwound. */
int cmac_seh_run(cmac_seh_body body, void *arg, cmac_seh_is_panic is_panic, cmac_seh_fault *out) {
#if defined(_MSC_VER)
    __try {
        body(arg);
    } __except (cmac_seh_filter(GetExceptionInformation(), is_panic, out)) {
        return 1;
    }
    return 0;
#else
    /* No `__try` with this compiler: the body runs unguarded. */
    (void)is_panic;
    (void)out;
    body(arg);
    return 0;
#endif
}

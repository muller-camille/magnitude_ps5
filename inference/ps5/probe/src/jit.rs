//! Executable code, the way the CPU backend makes it: pages written, then
//! sealed executable by `seismic-memory` (`CodePages`), with code from
//! Cranelift configured as `seismic-cpu`'s codegen policy configures it.

use cranelift_codegen::control::ControlPlane;
use cranelift_codegen::ir::{types, AbiParam, Function, InstBuilder, Signature, UserFuncName};
use cranelift_codegen::{settings, settings::Configurable, Context};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use seismic_memory::CodePages;

/// `seismic-cpu`'s shared Cranelift flags (`codegen.rs`, `SHARED_FLAGS`).
const SHARED_FLAGS: [(&str, &str); 5] = [
    ("use_colocated_libcalls", "false"),
    ("is_pic", "false"),
    ("opt_level", "speed"),
    ("machine_code_cfg_info", "true"),
    ("enable_nan_canonicalization", "false"),
];

/// Hand-written code (`mov eax, 42; ret`) in sealed pages, called: whether
/// the console lets a payload make its own memory executable at all.
pub fn code_pages() -> Result<String, String> {
    const RETURN_42: [u8; 6] = [0xB8, 0x2A, 0x00, 0x00, 0x00, 0xC3];
    let sealed = run_sealed(&RETURN_42, "code_pages")?;
    // SAFETY: the sealed pages hold a complete `extern "C" fn() -> u32`.
    let answer = unsafe {
        let function: extern "C" fn() -> u32 = std::mem::transmute(sealed.base().as_ptr());
        crate::say(".. code_pages: sealed, calling");
        function()
    };
    if answer == 42 {
        Ok("sealed RX pages ran and returned 42".into())
    } else {
        Err(format!("sealed code returned {answer}, expected 42"))
    }
}

/// `a + b` compiled by Cranelift for this host, sealed and called.
pub fn cranelift() -> Result<String, String> {
    let mut flags = settings::builder();
    for (name, value) in SHARED_FLAGS {
        flags.set(name, value).map_err(|error| format!("cranelift flag `{name}`: {error}"))?;
    }
    let isa = cranelift_native::builder()
        .map_err(|reason| format!("cranelift has no backend for this host: {reason}"))?
        .finish(settings::Flags::new(flags))
        .map_err(|error| error.to_string())?;

    let mut signature = Signature::new(isa.default_call_conv());
    signature.params.push(AbiParam::new(types::I64));
    signature.params.push(AbiParam::new(types::I64));
    signature.returns.push(AbiParam::new(types::I64));
    let mut function = Function::with_name_signature(UserFuncName::user(0, 0), signature);
    let mut scratch = FunctionBuilderContext::new();
    let mut builder = FunctionBuilder::new(&mut function, &mut scratch);
    let entry = builder.create_block();
    builder.append_block_params_for_function_params(entry);
    builder.switch_to_block(entry);
    builder.seal_block(entry);
    let (a, b) = (builder.block_params(entry)[0], builder.block_params(entry)[1]);
    let sum = builder.ins().iadd(a, b);
    builder.ins().return_(&[sum]);
    builder.finalize();

    let mut context = Context::for_function(function);
    let compiled = context
        .compile(isa.as_ref(), &mut ControlPlane::default())
        .map_err(|error| format!("cranelift compile: {:?}", error.inner))?;
    if !compiled.buffer.relocs().is_empty() {
        return Err("the compiled function has relocations; this check expects none".into());
    }
    let code = compiled.code_buffer().to_vec();
    let triple = isa.triple().to_string();

    let sealed = run_sealed(&code, "cranelift")?;
    // SAFETY: the sealed pages hold the compiled function, whose signature
    // is two i64 in and one out in the host's default calling convention.
    let sum = unsafe {
        let function: extern "C" fn(i64, i64) -> i64 = std::mem::transmute(sealed.base().as_ptr());
        crate::say(".. cranelift: sealed, calling");
        function(40, 2)
    };
    if sum == 42 {
        Ok(format!("{triple}: {} bytes compiled, sealed, called: 40 + 2 = 42", code.len()))
    } else {
        Err(format!("{triple}: compiled code returned {sum}, expected 42"))
    }
}

fn run_sealed(code: &[u8], check: &str) -> Result<seismic_memory::ExecutablePages, String> {
    let mut pages = CodePages::allocate(code.len()).map_err(|error| format!("allocate: {error}"))?;
    pages.image()[..code.len()].copy_from_slice(code);
    crate::say(&format!(".. {check}: written, sealing"));
    pages.seal(false).map_err(|error| format!("seal: {error}"))
}

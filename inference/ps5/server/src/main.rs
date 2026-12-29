//! The inference service as a PS5 payload, or as the Magnitude title (`PPSA99630`, step T3 of
//! `inference/ps5/README.md`): the service's own command line, with the FreeBSD 11 bridge linked
//! in, `ps5-std-rt` for a payload and `ps5-title-rt` for a title.

#[cfg(not(ps5_title))]
use ps5_std_rt as _;
#[cfg(ps5_title)]
use ps5_title_rt as _;

// What the service's dependencies take from a FreeBSD 12 system, beyond what the bridge gives
// std. (A title's `getentropy` is ps5-title-rt's.)
#[cfg(not(ps5_title))]
mod entropy;
mod kvm;
#[cfg(ps5_title)]
mod title;

fn main() -> anyhow::Result<()> {
    #[cfg(ps5_title)]
    title::started();
    let outcome = magnitude_service_server::cli::main();
    #[cfg(ps5_title)]
    title::say(&match &outcome {
        Ok(()) => "the service returned".to_owned(),
        Err(error) => format!("the service failed: {error:#}"),
    });
    outcome
}

//! Registers custom libgit2 transports. `git2::transport::register` is `unsafe`; this crate is
//! the workspace's single sanctioned exception to RS-04 and holds nothing else.
use std::sync::OnceLock;

use git2::transport::Transport;
use git2::{Error, Remote};

/// Builds the transport for one remote operation (git2's factory signature).
pub type Factory = Box<dyn Fn(&Remote<'_>) -> Result<Transport, Error> + Send + Sync + 'static>;

/// Registers each `(prefix, factory)` from `make` exactly once per process. Later calls do not
/// run `make` and return the first call's outcome (the error text if registration failed).
pub fn register_once(make: impl FnOnce() -> Vec<(&'static str, Factory)>) -> Result<(), String> {
    static DONE: OnceLock<Result<(), String>> = OnceLock::new();
    DONE.get_or_init(|| {
        for (prefix, factory) in make() {
            #[expect(
                unsafe_code,
                reason = "git2 offers no safe way to install a custom transport (RS-04 exception)"
            )]
            // SAFETY: git2 requires registration to be externally synchronised with transport
            // creation. This runs once per process (OnceLock is built on std::sync::Once), and
            // hopkeel-core's GitRemote calls it before every remote operation, so it completes
            // before any Hopkeel transport is created; nothing else in the process registers
            // transports. The factory is Send + Sync + 'static and owns no borrowed data.
            unsafe { git2::transport::register(prefix, factory) }
                .map_err(|e| e.message().to_owned())?;
        }
        Ok(())
    })
    .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registers_once_and_repeats_the_outcome() {
        let mut runs = 0;
        let f: Factory = Box::new(|_| Err(Error::from_str("unused")));
        assert_eq!(
            register_once(|| {
                runs += 1;
                vec![("hopkeel-test", f)]
            }),
            Ok(())
        );
        assert_eq!(
            register_once(|| {
                runs += 1;
                vec![]
            }),
            Ok(())
        );
        assert_eq!(runs, 1);
    }
}

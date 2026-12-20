//! `mcli scan`: every tracked file, through the same rules as `check`.
//! No policy here.

use mcli_core::Env;
use mcli_domain::verbs::{self, Listing, ScanInput, Tracked, VcsError};

use crate::adapters::{self, git, AdapterError};
use crate::cmd::check::{place, render, under_root, Agent, Place};
use crate::{hook, Outcome};

struct Index<'a>(&'a std::path::Path);

impl Listing for Index<'_> {
    fn tracked(&self) -> Result<Tracked, VcsError> {
        git::tracked(self.0).map_err(|AdapterError(why)| VcsError::Unread(why))
    }
}

pub(super) fn run(env: &dyn Env, paths: &[String], strict: bool, json: bool) -> Outcome {
    let checked = match place(env) {
        Err(why) => verbs::scan_failed(why),
        Ok(Place { home, cwd, root }) => match under_root(&root, &cwd, paths) {
            Err(why) => verbs::scan_failed(why),
            Ok(paths) => {
                let input = ScanInput {
                    paths,
                    strict,
                    on_unread: hook::action(&home, &root),
                };
                let agent = Agent {
                    home: &home,
                    root: &root,
                    bypass: env.var(hook::BYPASS).is_some_and(|why| !why.is_empty()),
                    actor: adapters::actor(env),
                };
                verbs::scan(&Index(&root), &agent, &input)
            }
        },
    };
    render("scan", checked, None, strict, json)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_scan_limit_is_the_engines() {
        assert_eq!(
            mcli_domain::verbs::SCAN_MAX_FILE,
            mcli_engine::MAX_CONTENT_BYTES as u64
        );
    }
}

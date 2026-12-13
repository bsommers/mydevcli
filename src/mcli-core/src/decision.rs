/// What a hook evaluation concludes. Ordered by severity, so `max` combines findings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Decision {
    Allow,
    Patch,
    Escalate,
    Deny,
}

/// How strongly a rule is applied. Ordered by strictness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Mode {
    Off,
    Shadow,
    Warn,
    Enforce,
}

#[cfg(test)]
mod tests {
    use super::*;

    // 01-TC-06
    #[test]
    fn decisions_order_by_severity() {
        use Decision::*;
        let ordered = [Allow, Patch, Escalate, Deny];
        for (i, a) in ordered.iter().enumerate() {
            for (j, b) in ordered.iter().enumerate() {
                assert_eq!((*a).max(*b), ordered[i.max(j)], "{a:?} vs {b:?}");
            }
        }
    }

    // 01-TC-06
    #[test]
    fn modes_order_by_strictness() {
        use Mode::*;
        let ordered = [Off, Shadow, Warn, Enforce];
        for (i, a) in ordered.iter().enumerate() {
            for (j, b) in ordered.iter().enumerate() {
                assert_eq!((*a).max(*b), ordered[i.max(j)], "{a:?} vs {b:?}");
            }
        }
    }
}

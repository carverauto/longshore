// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Small machines, each for one rule of the drawing or of the export
//! that the larger ones do not show.

use longshore_statechart::{signals, Event};

signals! {
    /// The machines' signals.
    pub enum Sig { B, C, K, K2, K3, W, X, Y, Z }
}

/// An event that is its signal.
#[derive(Clone, Copy, Debug)]
pub struct Ev(pub Sig);

impl Event for Ev {
    type Signal = Sig;
    fn signal(&self) -> Sig {
        self.0
    }
}

/// A context with two guards and two actions.
#[derive(Debug, Default)]
pub struct Cx {
    /// What its guard answers.
    pub holds: bool,
    /// The actions run.
    pub ran: Vec<&'static str>,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "a machine hands its guards and actions the event by reference"
)]
impl Cx {
    pub fn g(&self, _ev: &Ev) -> bool {
        self.holds
    }
    pub fn h(&self, _ev: &Ev) -> bool {
        !self.holds
    }
    pub fn first(&mut self, _ev: &Ev) {
        self.ran.push("first");
    }
    pub fn second(&mut self, _ev: &Ev) {
        self.ran.push("second");
    }
}

/// An ordinary net into `p` from above and a net into its history from
/// below: they meet on its rail, and take two lanes.
pub mod touching {
    use super::{Cx, Ev, Sig};
    use longshore_statechart::statechart;

    statechart! {
        machine Touching, context Cx, event Ev, signal Sig;
        initial -> a;
        state a {
            X -> p;
            K;
            K2;
            K3;
        }
        state p {
            initial -> q;
            history shallow -> q;
            Y -> p history;
        }
        state q : p {
        }
    }
}

/// Nets of one length: they take their lanes in the order of their first
/// rows. `q` has no row.
pub mod ties {
    use super::{Cx, Ev, Sig};
    use longshore_statechart::statechart;

    statechart! {
        machine Ties, context Cx, event Ev, signal Sig;
        initial -> z;
        state p {
            X -> q;
            K;
        }
        state y {
            Y -> p;
        }
        state q {
        }
        state z {
            Z -> y;
        }
    }
}

/// With `a` folded, the transition into the history of `b` and the one
/// to `c` both end on `a`, in its one net, with an arrowhead.
pub mod hidden {
    use super::{Cx, Ev, Sig};
    use longshore_statechart::statechart;

    statechart! {
        machine Hidden, context Cx, event Ev, signal Sig;
        initial -> a;
        state a {
            initial -> b;
            X -> z;
        }
        state b : a {
            initial -> c;
            history deep -> c;
        }
        state c : b {
        }
        state z {
            B -> b history;
            C -> c;
        }
    }
}

/// What the export's format has no like for: a guard and an `[else]`
/// whose whole outcome is `pass`, a guard whose choice leaves the event
/// to the parent on every branch, a choice of `[else]` alone, with an
/// action before it too, a state without a row, and a raw name.
pub mod shapes {
    use super::{Cx, Ev, Sig};
    use longshore_statechart::statechart;

    statechart! {
        machine Shapes, context Cx, event Ev, signal Sig;
        initial -> a;
        state a {
            initial -> r#loop;
            X -> b;
            Y -> a;
            Z -> a;
        }
        state r#loop : a {
            X {
                [g] { [else] pass; }
                [else] -> b;
            }
            Z {
                [g] -> b;
                [else] { [else] pass; }
            }
            Y {
                [else] -> b;
            }
            W / first {
                [else] / second;
            }
            K {
                [g] {
                    [h] pass;
                    [else] pass;
                }
                [else] -> b;
            }
        }
        state b {
        }
    }
}

/// Two lanes free over the range of the net into `c`: it takes the
/// innermost, beside the net into `a`, which is longer.
pub mod inner {
    use super::{Cx, Ev, Sig};
    use longshore_statechart::statechart;

    statechart! {
        machine Inner, context Cx, event Ev, signal Sig;
        initial -> a;
        state a {
            X -> b;
        }
        state b {
            Y -> a;
            Z -> c;
        }
        state c {
            K;
            K2;
            K3;
            W -> c;
        }
    }
}

/// Into the history of `p` from above and from below: its rail bears an
/// `H` either way, and so does `p` folded.
pub mod above {
    use super::{Cx, Ev, Sig};
    use longshore_statechart::statechart;

    statechart! {
        machine Above, context Cx, event Ev, signal Sig;
        initial -> a;
        state a {
            X -> p history;
        }
        state p {
            initial -> q;
            history shallow -> q;
            Z -> a;
        }
        state q : p {
            Y -> p history;
        }
    }
}

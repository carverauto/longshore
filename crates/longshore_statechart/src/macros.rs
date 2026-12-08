// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! `statechart!` and `signals!` (contract S0, S2). The declaration is
//! taken three times, a state's items one by one: for the count of rows,
//! for the graph, and for the dispatch. `macro_rules!` cannot make a name
//! from two, count, or look ahead, so a row's identity at its arm is its
//! index found by name in a `const` block.

/// Declare the signals of a machine: an enum, and its [`Signal`](crate::Signal).
#[macro_export]
macro_rules! signals {
    ($(#[$meta:meta])* $vis:vis enum $Sig:ident { $($name:ident),+ $(,)? }) => {
        $(#[$meta])*
        #[allow(non_camel_case_types, clippy::upper_case_acronyms)]
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
        $vis enum $Sig {
            $(
                #[doc = concat!("The signal `", stringify!($name), "`.")]
                $name
            ),+
        }

        impl $crate::Signal for $Sig {
            const COUNT: usize = [$(stringify!($name)),+].len();

            fn index(self) -> usize {
                self as usize
            }

            fn name(index: usize) -> &'static str {
                [$(stringify!($name)),+].get(index).copied().unwrap_or("")
            }
        }
    };
}

/// Declare a machine. See the crate's documentation, and for the grammar
/// `openspec/changes/archive/2026-12-08-add-statechart/design.md` ("S0 The grammar").
#[macro_export]
macro_rules! statechart {
    (
        machine $M:ident, context $Cx:ty, event $Ev:ty, signal $Sig:ty;
        $(generics [$($gen:tt)*];)?
        initial -> $init:ident $(/ $ia:ident)?;
        $( state $name:ident $(: $parent:ident)? { $($body:tt)* } )*
    ) => {
        /// The machine's states, in the order declared.
        #[allow(non_camel_case_types)]
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
        #[repr(u8)]
        pub enum State {
            $(
                #[doc = concat!("The state `", stringify!($name), "`.")]
                $name
            ),*
        }

        /// The rows of the machine's graph.
        pub const ROWS: usize = {
            let mut n = 1usize;
            $(
                n += 1;
                $crate::__statechart_rows!(@count n; $($body)*);
            )*
            n
        };

        /// The machine as data: its rows in model order, every name
        /// resolved, the notation's rules kept.
        pub const GRAPH: $crate::Graph<ROWS> = {
            // An initial transition's target that is no state is reported
            // at its name.
            let _: State = State::$init;
            let mut g = $crate::Graph::new().top(
                stringify!($init),
                $crate::__statechart_rows!(@name $($ia)?),
            );
            $(
                g = g.place(stringify!($name), $crate::__statechart_rows!(@name $($parent)?));
                $crate::__statechart_rows!(@rows g; $($body)*);
            )*
            g.checked()
        };

        /// The machine's states.
        pub const STATES: usize = GRAPH.states();

        const TABLES: $crate::Tables<STATES> = GRAPH.tables();
        const ALL: [State; STATES] = [$(State::$name),*];

        /// What a run took of the machine: every state entered, every
        /// outcome taken, every signal no state handled. Counted only with
        /// `longshore_statechart`'s feature `cover`.
        pub static COVER: $crate::Cover<ROWS, { STATES * <$Sig as $crate::Signal>::COUNT }> =
            $crate::Cover::new(<$Sig as $crate::Signal>::name);

        pub use $crate::Tran;

        /// The machine: its current leaf state, and what its states with
        /// history remember.
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
        pub struct $M {
            leaf: State,
            memory: [u8; STATES],
        }

        impl $M {
            /// The current leaf state.
            #[must_use]
            pub const fn leaf(&self) -> State {
                self.leaf
            }

            fn enter<$($($gen)*)?>(cx: &mut $Cx, state: u8) {
                COVER.hit(TABLES.row[state as usize]);
                match ALL[state as usize] {
                    $( State::$name => { $crate::__statechart_edges!(@edge entry cx; $($body)*); } )*
                }
            }

            fn exit<$($($gen)*)?>(cx: &mut $Cx, state: u8) {
                match ALL[state as usize] {
                    $( State::$name => { $crate::__statechart_edges!(@edge exit cx; $($body)*); } )*
                }
            }

            fn begin<$($($gen)*)?>(cx: &mut $Cx, state: u8) {
                if state == $crate::NO_STATE {
                    COVER.hit(0);
                    $( let () = cx.$ia(); )?
                    return;
                }
                COVER.hit(TABLES.initial_row[state as usize]);
                match ALL[state as usize] {
                    $( State::$name => { $crate::__statechart_edges!(@begin cx; $($body)*); } )*
                }
            }

            fn mark(row: u16) {
                COVER.hit(row);
            }

            /// Start the machine: its initial transition's action, its
            /// target entered from the outermost state down, and initial
            /// transitions to a leaf.
            pub fn start<$($($gen)*)?>(cx: &mut $Cx) -> $M {
                let mut memory = [$crate::NO_STATE; STATES];
                let hooks = $crate::Hooks::new(
                    |c: &mut $Cx, s: u8| Self::enter(c, s),
                    |c: &mut $Cx, s: u8| Self::exit(c, s),
                    |c: &mut $Cx, s: u8| Self::begin(c, s),
                    Self::mark,
                );
                let leaf = $crate::start(&TABLES, &mut memory, cx, &hooks);
                $M {
                    leaf: ALL[leaf as usize],
                    memory,
                }
            }

            /// Run one event to completion: the identity of the outcome
            /// that ended it, or none if no state handled its signal.
            pub fn dispatch<$($($gen)*)?>(&mut self, cx: &mut $Cx, ev: &$Ev) -> ::core::option::Option<$crate::Tran> {
                let sig = <$Ev as $crate::Event>::signal(ev);
                let mut state = self.leaf;
                loop {
                    match state {
                        $(
                            State::$name => {
                                $crate::__statechart_arms!(@arms [self cx ev sig state ($Cx) ($Sig) $name ($($parent)?)] {}
                                    $($body)*
                                );
                            }
                        )*
                    }
                }
            }
        }
    };
}

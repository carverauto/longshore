// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! `statechart!`, a state's entry and exit actions and the action of its
//! initial transition, each picked out of the state's items.

/// Part of [`statechart!`](crate::statechart); not for use by itself.
#[doc(hidden)]
#[macro_export]
macro_rules! __statechart_edges {
    // ---- a state's entry or exit action, and its initial action
    (@edge $which:ident $cx:ident;) => {};
    (@edge entry $cx:ident; entry / $a:ident; $($rest:tt)*) => { let () = $cx.$a(); };
    (@edge exit $cx:ident; exit / $a:ident; $($rest:tt)*) => { let () = $cx.$a(); };
    (@edge $which:ident $cx:ident; entry / $a:ident; $($rest:tt)*) => { $crate::__statechart_edges!(@edge $which $cx; $($rest)*); };
    (@edge $which:ident $cx:ident; exit / $a:ident; $($rest:tt)*) => { $crate::__statechart_edges!(@edge $which $cx; $($rest)*); };
    // Entry and exit stand first: nothing further down is one.
    (@edge $which:ident $cx:ident; $($other:tt)+) => {};

    (@begin $cx:ident;) => {};
    (@begin $cx:ident; entry / $a:ident; $($rest:tt)*) => { $crate::__statechart_edges!(@begin $cx; $($rest)*); };
    (@begin $cx:ident; exit / $a:ident; $($rest:tt)*) => { $crate::__statechart_edges!(@begin $cx; $($rest)*); };
    (@begin $cx:ident; initial -> $t:ident / $a:ident; $($rest:tt)*) => { let () = $cx.$a(); };
    (@begin $cx:ident; $($other:tt)+) => {};
}

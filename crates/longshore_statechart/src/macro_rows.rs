// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! `statechart!`, the declaration as data: the count of a state's rows,
//! and the rows themselves as calls on the graph's builder (contract S2).

/// Part of [`statechart!`](crate::statechart); not for use by itself.
#[doc(hidden)]
#[macro_export]
macro_rules! __statechart_rows {
    // ---- a name, or none
    (@name) => { "" };
    (@name $n:ident) => { stringify!($n) };

    // ---- the count of a state's rows
    (@count $n:ident;) => {};
    (@count $n:ident; entry / $a:ident; $($rest:tt)*) => { $n += 1; $crate::__statechart_rows!(@count $n; $($rest)*); };
    (@count $n:ident; exit / $a:ident; $($rest:tt)*) => { $n += 1; $crate::__statechart_rows!(@count $n; $($rest)*); };
    (@count $n:ident; initial -> $t:ident $(/ $a:ident)?; $($rest:tt)*) => { $n += 1; $crate::__statechart_rows!(@count $n; $($rest)*); };
    (@count $n:ident; history $kind:ident -> $t:ident; $($rest:tt)*) => { $n += 1; $crate::__statechart_rows!(@count $n; $($rest)*); };
    (@count $n:ident; $s0:ident $(, $s:ident)* $(/ $a:ident)? { $($br:tt)* } $($rest:tt)*) => {
        $n += 1;
        $crate::__statechart_rows!(@countb $n; $($br)*);
        $crate::__statechart_rows!(@count $n; $($rest)*);
    };
    (@count $n:ident; $s0:ident $(, $s:ident)* -> $t:ident history $(/ $a:ident)?; $($rest:tt)*) => { $n += 1; $crate::__statechart_rows!(@count $n; $($rest)*); };
    (@count $n:ident; $s0:ident $(, $s:ident)* -> $t:ident $(/ $a:ident)?; $($rest:tt)*) => { $n += 1; $crate::__statechart_rows!(@count $n; $($rest)*); };
    (@count $n:ident; $s0:ident $(, $s:ident)* / $a:ident; $($rest:tt)*) => { $n += 1; $crate::__statechart_rows!(@count $n; $($rest)*); };
    (@count $n:ident; $s0:ident $(, $s:ident)* pass; $($rest:tt)*) => { $n += 1; $crate::__statechart_rows!(@count $n; $($rest)*); };
    (@count $n:ident; $s0:ident $(, $s:ident)* ; $($rest:tt)*) => { $n += 1; $crate::__statechart_rows!(@count $n; $($rest)*); };

    (@countb $n:ident;) => {};
    (@countb $n:ident; [$g:ident] $(/ $a:ident)? { $($br:tt)* } $($rest:tt)*) => {
        $n += 1;
        $crate::__statechart_rows!(@countb $n; $($br)*);
        $crate::__statechart_rows!(@countb $n; $($rest)*);
    };
    (@countb $n:ident; [$g:ident] -> $t:ident history $(/ $a:ident)?; $($rest:tt)*) => { $n += 1; $crate::__statechart_rows!(@countb $n; $($rest)*); };
    (@countb $n:ident; [$g:ident] -> $t:ident $(/ $a:ident)?; $($rest:tt)*) => { $n += 1; $crate::__statechart_rows!(@countb $n; $($rest)*); };
    (@countb $n:ident; [$g:ident] / $a:ident; $($rest:tt)*) => { $n += 1; $crate::__statechart_rows!(@countb $n; $($rest)*); };
    (@countb $n:ident; [$g:ident] pass; $($rest:tt)*) => { $n += 1; $crate::__statechart_rows!(@countb $n; $($rest)*); };
    (@countb $n:ident; [$g:ident] ; $($rest:tt)*) => { $n += 1; $crate::__statechart_rows!(@countb $n; $($rest)*); };

    // ---- a state's rows
    (@rows $g:ident;) => {};
    (@rows $g:ident; entry / $a:ident; $($rest:tt)*) => {
        $g = $g.edge($crate::Kind::Entry, stringify!($a));
        $crate::__statechart_rows!(@rows $g; $($rest)*);
    };
    (@rows $g:ident; exit / $a:ident; $($rest:tt)*) => {
        $g = $g.edge($crate::Kind::Exit, stringify!($a));
        $crate::__statechart_rows!(@rows $g; $($rest)*);
    };
    (@rows $g:ident; initial -> $t:ident $(/ $a:ident)?; $($rest:tt)*) => {
        let _: State = State::$t;
        $g = $g.begin(stringify!($t), $crate::__statechart_rows!(@name $($a)?));
        $crate::__statechart_rows!(@rows $g; $($rest)*);
    };
    (@rows $g:ident; history shallow -> $t:ident; $($rest:tt)*) => {
        let _: State = State::$t;
        $g = $g.recall($crate::Memory::Shallow, stringify!($t));
        $crate::__statechart_rows!(@rows $g; $($rest)*);
    };
    (@rows $g:ident; history deep -> $t:ident; $($rest:tt)*) => {
        let _: State = State::$t;
        $g = $g.recall($crate::Memory::Deep, stringify!($t));
        $crate::__statechart_rows!(@rows $g; $($rest)*);
    };
    (@rows $g:ident; $s0:ident $(, $s:ident)* $(/ $a:ident)? { $($br:tt)* } $($rest:tt)*) => {
        $g = $g.on(
            &[stringify!($s0) $(, stringify!($s))*],
            $crate::Outcome::Choice,
            "",
            $crate::__statechart_rows!(@name $($a)?),
        );
        $crate::__statechart_rows!(@rowsb $g 1; $($br)*);
        $crate::__statechart_rows!(@rows $g; $($rest)*);
    };
    (@rows $g:ident; $s0:ident $(, $s:ident)* -> $t:ident history $(/ $a:ident)?; $($rest:tt)*) => {
        $g = $g.on(
            &[stringify!($s0) $(, stringify!($s))*],
            $crate::Outcome::History,
            stringify!($t),
            $crate::__statechart_rows!(@name $($a)?),
        );
        $crate::__statechart_rows!(@rows $g; $($rest)*);
    };
    (@rows $g:ident; $s0:ident $(, $s:ident)* -> $t:ident $(/ $a:ident)?; $($rest:tt)*) => {
        $g = $g.on(
            &[stringify!($s0) $(, stringify!($s))*],
            $crate::Outcome::Target,
            stringify!($t),
            $crate::__statechart_rows!(@name $($a)?),
        );
        $crate::__statechart_rows!(@rows $g; $($rest)*);
    };
    (@rows $g:ident; $s0:ident $(, $s:ident)* / $a:ident; $($rest:tt)*) => {
        $g = $g.on(&[stringify!($s0) $(, stringify!($s))*], $crate::Outcome::Internal, "", stringify!($a));
        $crate::__statechart_rows!(@rows $g; $($rest)*);
    };
    (@rows $g:ident; $s0:ident $(, $s:ident)* pass; $($rest:tt)*) => {
        $g = $g.on(&[stringify!($s0) $(, stringify!($s))*], $crate::Outcome::Pass, "", "");
        $crate::__statechart_rows!(@rows $g; $($rest)*);
    };
    (@rows $g:ident; $s0:ident $(, $s:ident)* ; $($rest:tt)*) => {
        $g = $g.on(&[stringify!($s0) $(, stringify!($s))*], $crate::Outcome::Internal, "", "");
        $crate::__statechart_rows!(@rows $g; $($rest)*);
    };

    (@rowsb $g:ident $d:expr;) => {};
    (@rowsb $g:ident $d:expr; [$gd:ident] $(/ $a:ident)? { $($br:tt)* } $($rest:tt)*) => {
        $g = $g.branch(stringify!($gd), $crate::Outcome::Choice, "", $crate::__statechart_rows!(@name $($a)?), $d);
        $crate::__statechart_rows!(@rowsb $g $d + 1; $($br)*);
        $crate::__statechart_rows!(@rowsb $g $d; $($rest)*);
    };
    (@rowsb $g:ident $d:expr; [$gd:ident] -> $t:ident history $(/ $a:ident)?; $($rest:tt)*) => {
        $g = $g.branch(stringify!($gd), $crate::Outcome::History, stringify!($t), $crate::__statechart_rows!(@name $($a)?), $d);
        $crate::__statechart_rows!(@rowsb $g $d; $($rest)*);
    };
    (@rowsb $g:ident $d:expr; [$gd:ident] -> $t:ident $(/ $a:ident)?; $($rest:tt)*) => {
        $g = $g.branch(stringify!($gd), $crate::Outcome::Target, stringify!($t), $crate::__statechart_rows!(@name $($a)?), $d);
        $crate::__statechart_rows!(@rowsb $g $d; $($rest)*);
    };
    (@rowsb $g:ident $d:expr; [$gd:ident] / $a:ident; $($rest:tt)*) => {
        $g = $g.branch(stringify!($gd), $crate::Outcome::Internal, "", stringify!($a), $d);
        $crate::__statechart_rows!(@rowsb $g $d; $($rest)*);
    };
    (@rowsb $g:ident $d:expr; [$gd:ident] pass; $($rest:tt)*) => {
        $g = $g.branch(stringify!($gd), $crate::Outcome::Pass, "", "", $d);
        $crate::__statechart_rows!(@rowsb $g $d; $($rest)*);
    };
    (@rowsb $g:ident $d:expr; [$gd:ident] ; $($rest:tt)*) => {
        $g = $g.branch(stringify!($gd), $crate::Outcome::Internal, "", "", $d);
        $crate::__statechart_rows!(@rowsb $g $d; $($rest)*);
    };
}

// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The machines declared for the tests, each as a subject of the
//! property: the machine `statechart!` made of it, and its context's
//! methods by name, for the interpreter.

use super::interp::World;
use super::{
    chart, deep_chart, lamp_chart, log_chart, pelican_chart, qhsmtst_chart, toaster_chart,
};
use longshore_statechart::{Counts, Row, Tran};

/// A machine made by `statechart!`, to be held to the interpreter.
pub trait Subject {
    /// Its context.
    type Cx: World + Default + std::fmt::Debug;
    /// The machine.
    type Machine;
    /// Its rows.
    fn rows() -> &'static [Row];
    /// Start it.
    fn start(cx: &mut Self::Cx) -> Self::Machine;
    /// Dispatch an event: the row of the outcome that ended it.
    fn dispatch(
        m: &mut Self::Machine,
        cx: &mut Self::Cx,
        ev: &<Self::Cx as World>::Ev,
    ) -> Option<Tran>;
    /// The name of its leaf state.
    fn leaf(m: &Self::Machine) -> String;
    /// How many signals it has.
    fn signals() -> usize;
    /// The name of the signal of index `signal`, and an event of it.
    fn event(signal: usize, bit: bool) -> (&'static str, <Self::Cx as World>::Ev);
    /// Set what its guards read, from `bits`.
    fn shake(cx: &mut Self::Cx, bits: u8);
    /// What its counters hold.
    fn counted() -> Counts;
    /// Clear its counters.
    fn reset();
}

macro_rules! subject {
    (
        $Name:ident, $chart:ident, $Machine:ident, $Cx:ty;
        signals [$($sig:ident)*];
        event |$s:ident, $bit:ident| $ev:expr;
        shake |$cx:ident, $bits:ident| $shake:block;
        guards [$($g:ident)*];
        acts [$($a:ident)*];
        edges [$($e:ident)*];
    ) => {
        impl World for $Cx {
            type Ev = $chart::Ev;
            fn guard(&self, name: &str, ev: &Self::Ev) -> bool {
                let _: &Self::Ev = ev;
                match name {
                    $(stringify!($g) => self.$g(ev),)*
                    other => panic!("no guard `{other}`"),
                }
            }
            fn act(&mut self, name: &str, ev: &Self::Ev) {
                let _: &Self::Ev = ev;
                match name {
                    $(stringify!($a) => self.$a(ev),)*
                    other => panic!("no action `{other}`"),
                }
            }
            fn edge(&mut self, name: &str) {
                match name {
                    $(stringify!($e) => self.$e(),)*
                    other => panic!("no entry, exit or initial action `{other}`"),
                }
            }
        }

        /// The machine as a subject.
        pub struct $Name;

        impl Subject for $Name {
            type Cx = $Cx;
            type Machine = $chart::$Machine;
            fn rows() -> &'static [Row] {
                static GRAPH: longshore_statechart::Graph<{ $chart::ROWS }> = $chart::GRAPH;
                GRAPH.rows()
            }
            fn start(cx: &mut Self::Cx) -> Self::Machine {
                $chart::$Machine::start(cx)
            }
            fn dispatch(m: &mut Self::Machine, cx: &mut Self::Cx, ev: &$chart::Ev) -> Option<Tran> {
                m.dispatch(cx, ev)
            }
            fn leaf(m: &Self::Machine) -> String {
                format!("{:?}", m.leaf())
            }
            fn signals() -> usize {
                [$(stringify!($sig)),*].len()
            }
            fn event(signal: usize, $bit: bool) -> (&'static str, $chart::Ev) {
                let _: bool = $bit;
                let all = [$(($chart::Sig::$sig, stringify!($sig))),*];
                let ($s, name) = all[signal % all.len()];
                (name, $ev)
            }
            fn shake($cx: &mut Self::Cx, $bits: u8) {
                let _: (&mut Self::Cx, u8) = ($cx, $bits);
                $shake
            }
            fn counted() -> Counts {
                $chart::COVER.read(&$chart::GRAPH)
            }
            fn reset() {
                $chart::COVER.reset();
            }
        }
    };
}

subject! {
    Every, chart, Every, chart::Core;
    signals [A B C D E F G H I J K L];
    event |s, bit| chart::Ev(s, bit);
    shake |cx, bits| {  };
    guards [holds never];
    acts [act first];
    edges [begin s_in s_out s_init s1_in s1_out s11_in s11_out s12_in s12_out s2_in s2_out s21_in s21_out t_in t_out];
}

subject! {
    Lamp, lamp_chart, Light, lamp_chart::Lamp<Vec<&'static str>>;
    signals [Switch Turn Tap];
    event |s, bit| lamp_chart::Ev(s);
    shake |cx, bits| {  };
    guards [];
    acts [];
    edges [lit dark dimmed full];
}

subject! {
    Log, log_chart, Log, log_chart::Core;
    signals [OPEN FAIL ENTRY_READ SYNCED CLOSE];
    event |s, bit| log_chart::Ev(s, bit);
    shake |cx, bits| {  };
    guards [chain_holds];
    acts [read_record take_entry raise_flushed];
    edges [count_open];
}

subject! {
    Toaster, toaster_chart, Toaster, toaster_chart::Oven;
    signals [OPEN CLOSE TOAST BAKE OFF];
    event |s, bit| toaster_chart::Ev(s);
    shake |cx, bits| {  };
    guards [];
    acts [];
    edges [door_closed nothing heater_on heater_off heating_init toasting baking toaster_off door_open_lamp_on lamp_off];
}

subject! {
    Pelican, pelican_chart, Pelican, pelican_chart::Crossing;
    signals [PEDS_WAITING TIMEOUT OFF ON];
    event |s, bit| pelican_chart::Ev(s);
    shake |cx, bits| { if bits & 0x80 != 0 { cx.flashes = bits % 7; } };
    guards [more on];
    acts [count_down dont_walk blank flash];
    edges [subscribe cars_red_peds_dont_walk cars_red cars_green disarm no_ped interruptible ped_wait cars_yellow peds_dont_walk peds_walk offline start_flashing];
}

subject! {
    QHsmTst, qhsmtst_chart, QHsmTst, qhsmtst_chart::Tst;
    signals [A B C D E F G H I TERMINATE];
    event |s, bit| qhsmtst_chart::Ev(s);
    shake |cx, bits| { if bits & 0x80 != 0 { cx.foo = bits & 1 == 1; } };
    guards [foo no_foo];
    acts [s_e terminate s1_i s1_a s1_b s1_f s1_c s11_h s11_g s2_f s2_c s21_g s21_a s21_b s211_h s211_d s_i s1_d s11_d s2_i];
    edges [top_init s_entry s_exit s1_entry s1_exit s11_entry s11_exit s2_entry s2_exit s21_entry s21_exit s211_entry s211_exit s_init s1_init s2_init s21_init];
}

subject! {
    Deep, deep_chart, Deep, deep_chart::Depth;
    signals [A B C D];
    event |s, bit| deep_chart::Ev(s);
    shake |cx, bits| {};
    guards [ok];
    acts [count];
    edges [down up];
}

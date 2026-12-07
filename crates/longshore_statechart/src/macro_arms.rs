// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! `statechart!`, the dispatch (contract S1, S2): a state's arms by
//! signal, an outcome carried out, a choice's branches in order, and a
//! signal no arm names left to the parent.

/// Part of [`statechart!`](crate::statechart); not for use by itself.
#[doc(hidden)]
#[macro_export]
macro_rules! __statechart_arms {
    // ---- the arms of a state's signals: gathered, then the match
    (@arms [$m:ident $cx:ident $ev:ident $sig:ident $st:ident ($Cx:ty) ($Sig:ty) $name:ident ($($parent:ident)?)] { $($arms:tt)* }) => {
        match $sig {
            $($arms)*
            #[allow(unreachable_patterns)]
            _ => $crate::__statechart_arms!(@up [$m $sig $st ($Sig)] $($parent)?),
        }
    };
    (@arms $c:tt $arms:tt entry / $a:ident; $($rest:tt)*) => { $crate::__statechart_arms!(@arms $c $arms $($rest)*) };
    (@arms $c:tt $arms:tt exit / $a:ident; $($rest:tt)*) => { $crate::__statechart_arms!(@arms $c $arms $($rest)*) };
    (@arms $c:tt $arms:tt initial -> $t:ident $(/ $a:ident)?; $($rest:tt)*) => { $crate::__statechart_arms!(@arms $c $arms $($rest)*) };
    (@arms $c:tt $arms:tt history $kind:ident -> $t:ident; $($rest:tt)*) => { $crate::__statechart_arms!(@arms $c $arms $($rest)*) };
    (@arms [$m:ident $cx:ident $ev:ident $sig:ident $st:ident ($Cx:ty) ($Sig:ty) $name:ident $p:tt] { $($arms:tt)* }
        $s0:ident $(, $s:ident)* $(/ $a:ident)? { $($br:tt)* } $($rest:tt)*) => {
        $crate::__statechart_arms!(@arms [$m $cx $ev $sig $st ($Cx) ($Sig) $name $p] { $($arms)*
            <$Sig>::$s0 $(| <$Sig>::$s)* => {
                $crate::__statechart_arms!(@out [$m $cx $ev $sig $st ($Cx) ($Sig) $name $p] $s0 [] $(/ $a)? { $($br)* });
            }
        } $($rest)*)
    };
    (@arms [$m:ident $cx:ident $ev:ident $sig:ident $st:ident ($Cx:ty) ($Sig:ty) $name:ident $p:tt] { $($arms:tt)* }
        $s0:ident $(, $s:ident)* -> $t:ident history $(/ $a:ident)?; $($rest:tt)*) => {
        $crate::__statechart_arms!(@arms [$m $cx $ev $sig $st ($Cx) ($Sig) $name $p] { $($arms)*
            <$Sig>::$s0 $(| <$Sig>::$s)* => {
                $crate::__statechart_arms!(@out [$m $cx $ev $sig $st ($Cx) ($Sig) $name $p] $s0 [] -> $t history $(/ $a)?;);
            }
        } $($rest)*)
    };
    (@arms [$m:ident $cx:ident $ev:ident $sig:ident $st:ident ($Cx:ty) ($Sig:ty) $name:ident $p:tt] { $($arms:tt)* }
        $s0:ident $(, $s:ident)* -> $t:ident $(/ $a:ident)?; $($rest:tt)*) => {
        $crate::__statechart_arms!(@arms [$m $cx $ev $sig $st ($Cx) ($Sig) $name $p] { $($arms)*
            <$Sig>::$s0 $(| <$Sig>::$s)* => {
                $crate::__statechart_arms!(@out [$m $cx $ev $sig $st ($Cx) ($Sig) $name $p] $s0 [] -> $t $(/ $a)?;);
            }
        } $($rest)*)
    };
    (@arms [$m:ident $cx:ident $ev:ident $sig:ident $st:ident ($Cx:ty) ($Sig:ty) $name:ident $p:tt] { $($arms:tt)* }
        $s0:ident $(, $s:ident)* / $a:ident; $($rest:tt)*) => {
        $crate::__statechart_arms!(@arms [$m $cx $ev $sig $st ($Cx) ($Sig) $name $p] { $($arms)*
            <$Sig>::$s0 $(| <$Sig>::$s)* => {
                $crate::__statechart_arms!(@out [$m $cx $ev $sig $st ($Cx) ($Sig) $name $p] $s0 [] / $a;);
            }
        } $($rest)*)
    };
    (@arms [$m:ident $cx:ident $ev:ident $sig:ident $st:ident ($Cx:ty) ($Sig:ty) $name:ident $p:tt] { $($arms:tt)* }
        $s0:ident $(, $s:ident)* pass; $($rest:tt)*) => {
        $crate::__statechart_arms!(@arms [$m $cx $ev $sig $st ($Cx) ($Sig) $name $p] { $($arms)*
            <$Sig>::$s0 $(| <$Sig>::$s)* => {
                $crate::__statechart_arms!(@out [$m $cx $ev $sig $st ($Cx) ($Sig) $name $p] $s0 [] pass;);
            }
        } $($rest)*)
    };
    (@arms [$m:ident $cx:ident $ev:ident $sig:ident $st:ident ($Cx:ty) ($Sig:ty) $name:ident $p:tt] { $($arms:tt)* }
        $s0:ident $(, $s:ident)* ; $($rest:tt)*) => {
        $crate::__statechart_arms!(@arms [$m $cx $ev $sig $st ($Cx) ($Sig) $name $p] { $($arms)*
            <$Sig>::$s0 $(| <$Sig>::$s)* => {
                $crate::__statechart_arms!(@out [$m $cx $ev $sig $st ($Cx) ($Sig) $name $p] $s0 [] ;);
            }
        } $($rest)*)
    };

    // ---- a signal no arm of the state names: the parent's, or no one's
    (@up [$m:ident $sig:ident $st:ident ($Sig:ty)]) => {{
        COVER.miss(
            $m.leaf as u8,
            <$Sig as $crate::Signal>::index($sig),
            <$Sig as $crate::Signal>::COUNT,
        );
        return ::core::option::Option::None;
    }};
    (@up [$m:ident $sig:ident $st:ident ($Sig:ty)] $parent:ident) => {{
        $st = State::$parent;
        continue;
    }};

    // ---- the row of an outcome, found by name when the crate is compiled
    (@row $name:ident $s0:ident [$($path:ident)*]) => {
        const { GRAPH.find(stringify!($name), stringify!($s0), &[$(stringify!($path)),*]) }
    };

    // ---- an outcome
    (@out [$m:ident $cx:ident $ev:ident $sig:ident $st:ident ($Cx:ty) ($Sig:ty) $name:ident $p:tt]
        $s0:ident $path:tt -> $t:ident history $(/ $a:ident)?;) => {
        $crate::__statechart_arms!(@go [$m $cx $ev ($Cx) $name] $s0 $path $t true $($a)?);
    };
    (@out [$m:ident $cx:ident $ev:ident $sig:ident $st:ident ($Cx:ty) ($Sig:ty) $name:ident $p:tt]
        $s0:ident $path:tt -> $t:ident $(/ $a:ident)?;) => {
        $crate::__statechart_arms!(@go [$m $cx $ev ($Cx) $name] $s0 $path $t false $($a)?);
    };
    (@out [$m:ident $cx:ident $ev:ident $sig:ident $st:ident ($Cx:ty) ($Sig:ty) $name:ident $p:tt]
        $s0:ident $path:tt / $a:ident;) => {{
        let () = $cx.$a($ev);
        let tran: $crate::Tran = $crate::__statechart_arms!(@row $name $s0 $path);
        COVER.hit(tran.row());
        return ::core::option::Option::Some(tran);
    }};
    (@out [$m:ident $cx:ident $ev:ident $sig:ident $st:ident ($Cx:ty) ($Sig:ty) $name:ident $p:tt]
        $s0:ident $path:tt ;) => {{
        let tran: $crate::Tran = $crate::__statechart_arms!(@row $name $s0 $path);
        COVER.hit(tran.row());
        return ::core::option::Option::Some(tran);
    }};
    (@out [$m:ident $cx:ident $ev:ident $sig:ident $st:ident ($Cx:ty) ($Sig:ty) $name:ident ($($parent:ident)?)]
        $s0:ident $path:tt pass;) => {{
        let passed: $crate::Tran = $crate::__statechart_arms!(@row $name $s0 $path);
        COVER.hit(passed.row());
        $crate::__statechart_arms!(@up [$m $sig $st ($Sig)] $($parent)?)
    }};
    (@out [$m:ident $cx:ident $ev:ident $sig:ident $st:ident ($Cx:ty) ($Sig:ty) $name:ident $p:tt]
        $s0:ident $path:tt / $a:ident { $($br:tt)* }) => {{
        let () = $cx.$a($ev);
        $crate::__statechart_arms!(@choice [$m $cx $ev $sig $st ($Cx) ($Sig) $name $p] $s0 $path $($br)*);
    }};
    (@out $c:tt $s0:ident $path:tt { $($br:tt)* }) => {
        $crate::__statechart_arms!(@choice $c $s0 $path $($br)*);
    };
    // An outcome with a branch after it: only `[else]`'s comes here so.
    (@out $c:tt $s0:ident $path:tt -> $t:ident history $(/ $a:ident)?; [$g:ident] $($more:tt)*) => { $crate::__statechart_arms!(@late $c $s0); };
    (@out $c:tt $s0:ident $path:tt -> $t:ident $(/ $a:ident)?; [$g:ident] $($more:tt)*) => { $crate::__statechart_arms!(@late $c $s0); };
    (@out $c:tt $s0:ident $path:tt / $a:ident; [$g:ident] $($more:tt)*) => { $crate::__statechart_arms!(@late $c $s0); };
    (@out $c:tt $s0:ident $path:tt pass; [$g:ident] $($more:tt)*) => { $crate::__statechart_arms!(@late $c $s0); };
    (@out $c:tt $s0:ident $path:tt ; [$g:ident] $($more:tt)*) => { $crate::__statechart_arms!(@late $c $s0); };
    (@out $c:tt $s0:ident $path:tt $(/ $a:ident)? { $($br:tt)* } [$g:ident] $($more:tt)*) => { $crate::__statechart_arms!(@late $c $s0); };

    // ---- a transition carried out
    (@go [$m:ident $cx:ident $ev:ident ($Cx:ty) $name:ident] $s0:ident $path:tt $t:ident $history:tt $($a:ident)?) => {{
        let tran: $crate::Tran = $crate::__statechart_arms!(@row $name $s0 $path);
        COVER.hit(tran.row());
        let hooks = $crate::Hooks::new(
                    |c: &mut $Cx, s: u8| Self::enter(c, s),
                    |c: &mut $Cx, s: u8| Self::exit(c, s),
                    |c: &mut $Cx, s: u8| Self::begin(c, s),
                    Self::mark,
                );
        let step = $crate::Step::new(State::$name as u8, State::$t as u8, $history);
        let leaf = $crate::transit(
            &TABLES,
            &mut $m.memory,
            $cx,
            ($m.leaf as u8, step),
            &hooks,
            |acting: &mut $Cx| {
                let _ = &acting;
                $( let () = acting.$a($ev); )?
            },
        );
        $m.leaf = ALL[leaf as usize];
        return ::core::option::Option::Some(tran);
    }};

    // ---- a choice: its branches in order, the last `[else]`
    (@choice $c:tt $s0:ident [$($path:ident)*] [else] $($out:tt)*) => {
        $crate::__statechart_arms!(@out $c $s0 [$($path)* else] $($out)*);
    };
    (@choice [$m:ident $cx:ident $ev:ident $sig:ident $st:ident ($Cx:ty) ($Sig:ty) $name:ident $p:tt]
        $s0:ident [$($path:ident)*] [$g:ident] $(/ $a:ident)? { $($br:tt)* } $($rest:tt)+) => {
        if <$Cx>::$g(&*$cx, $ev) {
            $crate::__statechart_arms!(@out [$m $cx $ev $sig $st ($Cx) ($Sig) $name $p] $s0 [$($path)* $g] $(/ $a)? { $($br)* });
        } else {
            $crate::__statechart_arms!(@choice [$m $cx $ev $sig $st ($Cx) ($Sig) $name $p] $s0 [$($path)*] $($rest)+);
        }
    };
    (@choice [$m:ident $cx:ident $ev:ident $sig:ident $st:ident ($Cx:ty) ($Sig:ty) $name:ident $p:tt]
        $s0:ident [$($path:ident)*] [$g:ident] -> $t:ident history $(/ $a:ident)?; $($rest:tt)+) => {
        if <$Cx>::$g(&*$cx, $ev) {
            $crate::__statechart_arms!(@out [$m $cx $ev $sig $st ($Cx) ($Sig) $name $p] $s0 [$($path)* $g] -> $t history $(/ $a)?;);
        } else {
            $crate::__statechart_arms!(@choice [$m $cx $ev $sig $st ($Cx) ($Sig) $name $p] $s0 [$($path)*] $($rest)+);
        }
    };
    (@choice [$m:ident $cx:ident $ev:ident $sig:ident $st:ident ($Cx:ty) ($Sig:ty) $name:ident $p:tt]
        $s0:ident [$($path:ident)*] [$g:ident] -> $t:ident $(/ $a:ident)?; $($rest:tt)+) => {
        if <$Cx>::$g(&*$cx, $ev) {
            $crate::__statechart_arms!(@out [$m $cx $ev $sig $st ($Cx) ($Sig) $name $p] $s0 [$($path)* $g] -> $t $(/ $a)?;);
        } else {
            $crate::__statechart_arms!(@choice [$m $cx $ev $sig $st ($Cx) ($Sig) $name $p] $s0 [$($path)*] $($rest)+);
        }
    };
    (@choice [$m:ident $cx:ident $ev:ident $sig:ident $st:ident ($Cx:ty) ($Sig:ty) $name:ident $p:tt]
        $s0:ident [$($path:ident)*] [$g:ident] / $a:ident; $($rest:tt)+) => {
        if <$Cx>::$g(&*$cx, $ev) {
            $crate::__statechart_arms!(@out [$m $cx $ev $sig $st ($Cx) ($Sig) $name $p] $s0 [$($path)* $g] / $a;);
        } else {
            $crate::__statechart_arms!(@choice [$m $cx $ev $sig $st ($Cx) ($Sig) $name $p] $s0 [$($path)*] $($rest)+);
        }
    };
    (@choice [$m:ident $cx:ident $ev:ident $sig:ident $st:ident ($Cx:ty) ($Sig:ty) $name:ident $p:tt]
        $s0:ident [$($path:ident)*] [$g:ident] pass; $($rest:tt)+) => {
        if <$Cx>::$g(&*$cx, $ev) {
            $crate::__statechart_arms!(@out [$m $cx $ev $sig $st ($Cx) ($Sig) $name $p] $s0 [$($path)* $g] pass;);
        } else {
            $crate::__statechart_arms!(@choice [$m $cx $ev $sig $st ($Cx) ($Sig) $name $p] $s0 [$($path)*] $($rest)+);
        }
    };
    (@choice [$m:ident $cx:ident $ev:ident $sig:ident $st:ident ($Cx:ty) ($Sig:ty) $name:ident $p:tt]
        $s0:ident [$($path:ident)*] [$g:ident] ; $($rest:tt)+) => {
        if <$Cx>::$g(&*$cx, $ev) {
            $crate::__statechart_arms!(@out [$m $cx $ev $sig $st ($Cx) ($Sig) $name $p] $s0 [$($path)* $g] ;);
        } else {
            $crate::__statechart_arms!(@choice [$m $cx $ev $sig $st ($Cx) ($Sig) $name $p] $s0 [$($path)*] $($rest)+);
        }
    };
    // A choice whose last branch has a guard, or that has no branch: what
    // is no branch at all is left to the compiler's own message.
    (@choice $c:tt $s0:ident $path:tt) => { $crate::__statechart_arms!(@late $c $s0); };
    (@choice $c:tt $s0:ident $path:tt [$g:ident] -> $t:ident history $(/ $a:ident)?;) => { $crate::__statechart_arms!(@late $c $s0); };
    (@choice $c:tt $s0:ident $path:tt [$g:ident] -> $t:ident $(/ $a:ident)?;) => { $crate::__statechart_arms!(@late $c $s0); };
    (@choice $c:tt $s0:ident $path:tt [$g:ident] / $a:ident;) => { $crate::__statechart_arms!(@late $c $s0); };
    (@choice $c:tt $s0:ident $path:tt [$g:ident] pass;) => { $crate::__statechart_arms!(@late $c $s0); };
    (@choice $c:tt $s0:ident $path:tt [$g:ident] ;) => { $crate::__statechart_arms!(@late $c $s0); };
    (@choice $c:tt $s0:ident $path:tt [$g:ident] $(/ $a:ident)? { $($br:tt)* }) => { $crate::__statechart_arms!(@late $c $s0); };

    // ---- a choice whose last branch is not its `[else]`
    (@late [$m:ident $cx:ident $ev:ident $sig:ident $st:ident ($Cx:ty) ($Sig:ty) $name:ident $p:tt] $s0:ident) => {
        compile_error!(concat!(
            "a choice ends in `[else]`: state `",
            stringify!($name),
            "`, signal `",
            stringify!($s0),
            "`"
        ));
    };
}

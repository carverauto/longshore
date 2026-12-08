// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The drawing of a graph made at random keeps S5's rules, whole, without
//! briefs, folded by name and by level, and with counts: each net's
//! stretch of a lane begun, ended and with one end on a rail, each in the
//! innermost lane its shorter neighbours left free, and the export names
//! every state once.

use super::random::{coin, graph, NAMES, ROWS};
use hegel::generators as gs;
use hegel::TestCase;
use longshore_statechart::{draw, to_qmodel, Counts, Kind, Outcome, View};

/// One net's stretch of a lane, from the cell at `from`, read downward:
/// it begins where a line turns down into the lane or on its rail, has
/// one end on a rail, and ends where a line turns up or on the rail.
/// Nets may follow one another in a lane without a cell between. The
/// cell after it.
fn net_ends(cells: &[char], from: usize) -> Option<usize> {
    let goes_on = |at: usize| matches!(cells.get(at), Some('│' | '┤' | '┘'));
    let mut rails = usize::from(matches!(cells[from], '▲' | 'H'));
    if !matches!(cells[from], '┐' | '▲' | 'H') || (rails == 1 && !goes_on(from + 1)) {
        return None;
    }
    let mut at = from + 1;
    loop {
        match cells.get(at)? {
            '│' | '┤' => {}
            // From above and from below: it goes on.
            '◆' if goes_on(at + 1) => rails += 1,
            // Into a history: from above, or from both.
            'H' if goes_on(at + 1) => rails += 1,
            'H' | '▼' => return (rails == 0).then_some(at + 1),
            '┘' => return (rails == 1).then_some(at + 1),
            _ => return None,
        }
        at += 1;
    }
}

/// The lane glyphs of a drawing hold together, column by column, and a
/// line turns into a lane from its left: each net's stretch, as its lane
/// and its first and last line.
fn stretches(drawn: &str) -> Vec<(usize, usize, usize)> {
    let lines: Vec<Vec<char>> = drawn.lines().map(|l| l.chars().collect()).collect();
    let first = lines[0].iter().position(|&c| c == '─').unwrap() + 1;
    let widest = lines.iter().map(Vec::len).max().unwrap();
    let mut found = Vec::new();
    for column in (first..widest).step_by(2) {
        let cells: Vec<char> = lines
            .iter()
            .map(|l| l.get(column).copied().unwrap_or(' '))
            .collect();
        let mut at = 0;
        while at < cells.len() {
            if matches!(cells[at], ' ' | '═' | '─') {
                at += 1;
                continue;
            }
            let Some(next) = net_ends(&cells, at) else {
                panic!("column {column}, from line {at}: {cells:?}\n{drawn}");
            };
            found.push(((column - first) / 2, at, next - 1));
            at = next;
        }
        for line in &lines {
            if matches!(line.get(column), Some('┐' | '┘' | '┤')) {
                assert_eq!(line[column - 1], '─', "column {column}\n{drawn}");
            }
        }
    }
    found
}

/// Nets are placed shortest first, ties by their first line, each in the
/// innermost lane free over its whole range: so a net in lane `k` meets,
/// in every lane inside it, a net over its range placed before it.
fn lanes_are_innermost(drawn: &str) {
    let found = stretches(drawn);
    let before = |(_, a, b): (usize, usize, usize), (_, c, d): (usize, usize, usize)| {
        (b - a, a) < (d - c, c)
    };
    for &net in &found {
        let (lane, first, last) = net;
        for inner in 0..lane {
            let met = found.iter().any(|&other| {
                other.0 == inner && !(last < other.1 || first > other.2) && before(other, net)
            });
            assert!(
                met,
                "lane {inner} is free over lines {first} to {last}\n{drawn}"
            );
        }
    }
}

#[hegel::test(derandomize = true, database = None::<String>, test_cases = 400)]
fn the_drawing_of_any_graph_holds_together_whole_and_folded(tc: TestCase) {
    let (made, states) = graph(&tc);
    let rows = made.rows();
    let whole = draw(rows, &View::new());
    // One line a row, and one turn into a lane for each row that leads
    // to a state.
    assert_eq!(whole.lines().count(), ROWS);
    let leading = rows
        .iter()
        .filter(|r| matches!(r.outcome, Outcome::Target | Outcome::History))
        .count();
    let turns = whole
        .chars()
        .filter(|c| matches!(c, '┐' | '┘' | '┤'))
        .count();
    assert_eq!(turns, leading, "{whole}");
    // A state's rail bears an arrowhead if a transition leads to it, and
    // an `H` if one enters its history: two nets, and never one lane.
    let lanes_from = whole.lines().next().unwrap().chars().position(|c| c == '─');
    for (line, (at, row)) in whole.lines().zip(rows.iter().enumerate()) {
        if row.kind != Kind::State {
            continue;
        }
        let into = |how: Outcome| rows.iter().any(|r| r.outcome == how && r.to as usize == at);
        let lanes: String = line.chars().skip(lanes_from.unwrap()).collect();
        let arrow = lanes.contains(['▼', '▲', '◆']);
        assert_eq!(arrow, into(Outcome::Target), "`{}`\n{whole}", row.name);
        let history = lanes.contains('H');
        assert_eq!(history, into(Outcome::History), "`{}`\n{whole}", row.name);
    }
    let folded: Vec<&str> = NAMES[..states]
        .iter()
        .copied()
        .filter(|_| coin(&tc))
        .collect();
    let counts = Counts::new((0..ROWS as u64).map(|i| i % 3).collect(), Vec::new());
    let level = 1 + tc.draw(gs::integers::<u8>().min_value(0).max_value(3));
    let views = [
        View::new(),
        View::new().briefs(false),
        View::new().fold(&folded),
        View::new().level(level),
        View::new().fold(&folded).counts(&counts),
    ];
    for (at, view) in views.iter().enumerate() {
        let drawn = draw(rows, view);
        assert_eq!(drawn, draw(rows, view), "the same bytes again");
        assert!(drawn.ends_with('\n'));
        assert!(
            drawn.lines().all(|l| !l.is_empty() && l == l.trim_end()),
            "{drawn}"
        );
        // Counts stand to the right of the lanes; the lanes are judged
        // without them.
        if at < 4 {
            lanes_are_innermost(&drawn);
        }
        let rails = drawn.lines().filter(|l| l.contains('═')).count();
        let shown = drawn.lines().count();
        assert!(rails >= 1 && rails <= states && shown <= ROWS, "{drawn}");
    }
    // The export names every state once, and a state without a row is one
    // element, closed where it opens.
    let exported = to_qmodel("Any", rows).unwrap();
    assert_eq!(exported.matches("<state name=").count(), states);
    let alone = exported
        .lines()
        .filter(|l| l.starts_with("<state ") && l.ends_with("/>"))
        .count();
    assert_eq!(exported.matches("</state>").count() + alone, states);
}

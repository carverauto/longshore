// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A graph of 65,536 rows. It is built here and not declared: a
//! declaration of that many rows would take the compiler minutes to read,
//! and `checked` refuses the count before it reads a row.

use longshore_statechart::Graph;

const GRAPH: Graph<65536> = Graph::new().checked();

fn main() {
    assert_eq!(GRAPH.rows().len(), 65536);
}

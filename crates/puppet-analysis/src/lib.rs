//! Analysis of Puppet / OpenVox code: lexer, parser, semantic checks, lint
//! rules and safe fixes. Shared by the `puppet-ls` language server and the
//! `puppet-lint-rs` linter.

pub mod builtins;
pub mod check;
pub mod data;
pub mod epp;
pub mod erb;
pub mod fix;
pub mod index;
pub mod lexer;
pub mod lint;
pub mod parser;
pub mod sem;
pub mod style;
pub mod types;

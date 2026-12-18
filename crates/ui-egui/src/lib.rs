//! CashCraft's interface.
#![forbid(unsafe_code)]

mod datafile;
mod dialogs;
mod envelopes;
mod forecast;
pub mod gui;
mod help;
mod investments;
mod invoices;
mod ledger;
mod menu;
mod reconcile;
mod rules;
mod software;
pub mod updates;
mod views;

#[cfg(test)]
mod tests;

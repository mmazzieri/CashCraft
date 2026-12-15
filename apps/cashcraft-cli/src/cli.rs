//! The command line. Each command becomes an operation of `ops` (the same as in the MCP server)
//! and prints a readable table, or JSON with `--json`. The help is in English; what is printed is
//! in the language in use.

use anyhow::{Result, anyhow, bail};
use cashcraft_engine::db::Db;
use cashcraft_engine::duplicates::Reason;
use cashcraft_engine::i18n::{Lang, tr, trf, trn, with_lang};
use cashcraft_engine::ledger::Class;
use cashcraft_engine::money::{fmt_date, fmt_eur, fmt_plain, parse_amount_with, parse_date};
use cashcraft_engine::ops;
use cashcraft_engine::store::{self, Home, Shared};
use clap::{Args, Subcommand};
use serde_json::{Map, Value, json};
use std::path::PathBuf;

#[derive(Subcommand, Debug)]
pub enum Cmd {
    /// Start the MCP server on stdin/stdout. CSV files are read only from the read folder and
    /// exports are written only in the write folder.
    Mcp {
        /// Folder the agent may read CSV files from
        #[arg(long)]
        automation_read_root: PathBuf,
        /// Folder the agent may write exports to
        #[arg(long)]
        automation_write_root: PathBuf,
    },
    /// Accounts
    #[command(subcommand, visible_alias = "conti")]
    Accounts(AccountsCmd),
    /// Transactions
    #[command(subcommand, visible_aliases = ["transactions", "movimenti"])]
    Tx(TxCmd),
    /// Transfer between two accounts
    #[command(visible_alias = "giroconto")]
    Transfer {
        #[arg(long)]
        from: String,
        #[arg(long)]
        to: String,
        #[arg(long, allow_hyphen_values = true)]
        amount: String,
        #[arg(long)]
        date: Option<String>,
        #[arg(long)]
        memo: Option<String>,
        /// Repeat it: every how many units (the next ones are scheduled from one period later)
        #[arg(long)]
        every: Option<i64>,
        /// Repeat it: day, week, month or year (default month)
        #[arg(long)]
        unit: Option<String>,
        /// End the repetition: the last day it may fall on
        #[arg(long)]
        until: Option<String>,
        /// End the repetition after this many times in all, the first included
        #[arg(long)]
        times: Option<i64>,
    },
    /// Import a statement (CSV, .xls, .xlsx, OFX or the PDF of a credit card) into an account
    #[command(visible_alias = "importa")]
    Import {
        file: PathBuf,
        /// Account to import into (name or id)
        #[arg(long, short)]
        account: String,
        /// Show what would be imported, without saving
        #[arg(long)]
        dry_run: bool,
        /// Import a card statement even if its rows do not add up to its totals
        #[arg(long)]
        allow_mismatch: bool,
        /// Import the statement of a card into an account that is not a credit card
        #[arg(long)]
        any_account: bool,
        /// Rows that are in the books already, among those that may be: numbers, with =id for another transaction
        /// than the proposed one ("2,5=31"), and "same" for those that are surely the same
        #[arg(long)]
        skip_rows: Option<String>,
        /// Rows that are other transactions, among those that may be there: numbers, or "all" that are left
        #[arg(long)]
        add_rows: Option<String>,
        #[command(flatten)]
        cols: ColumnArgs,
    },
    /// Analyze a statement (CSV, .xls, .xlsx, OFX or the PDF of a credit card) without importing it
    #[command(visible_alias = "anteprima")]
    Preview {
        file: PathBuf,
        #[arg(long, default_value_t = 10)]
        limit: usize,
        /// Account to look for likely duplicates in (name or id)
        #[arg(long, short)]
        account: Option<String>,
        #[command(flatten)]
        cols: ColumnArgs,
    },
    /// Columns remembered for each layout of CSV and Excel files
    #[command(subcommand, visible_alias = "colonne")]
    Columns(ColumnsCmd),
    /// Credit card statements and the bank's lines that pay them
    #[command(subcommand, visible_alias = "carte")]
    Cards(CardsCmd),
    /// Reconcile an account with a bank statement
    #[command(subcommand, visible_alias = "riconcilia")]
    Reconcile(ReconcileCmd),
    /// Categories
    #[command(subcommand, visible_alias = "categorie")]
    Categories(CatCmd),
    /// Monthly budgets
    #[command(subcommand)]
    Budget(BudgetCmd),
    /// Zero-based budget: every euro that arrives is assigned to an envelope
    #[command(subcommand, visible_alias = "buste")]
    Envelopes(EnvelopeCmd),
    /// Automatic categorization rules
    #[command(subcommand, visible_alias = "regole")]
    Rules(RulesCmd),
    /// Projected balance of the accounts from the scheduled transactions, and the first day below the minimum
    #[command(visible_alias = "previsione")]
    Forecast {
        #[arg(long, short)]
        account: Option<String>,
        /// Days ahead (default 90)
        #[arg(long)]
        days: Option<i64>,
    },
    /// Reports
    #[command(subcommand)]
    Report(ReportCmd),
    /// Scheduled (recurring) transactions
    #[command(subcommand, visible_alias = "pianificati")]
    Scheduled(SchedCmd),
    /// Double-entry ledger: chart of accounts, entries, trial balance
    #[command(subcommand, visible_alias = "contabilita")]
    Ledger(LedgerCmd),
    /// Quotes, invoices and credit notes, with their customers and items
    #[command(subcommand, visible_alias = "fatture")]
    Invoices(crate::sales::SalesCmd),
    /// Export transactions to CSV, in the layout of the language in use
    #[command(visible_alias = "esporta")]
    Export {
        file: PathBuf,
        #[arg(long)]
        account: Option<String>,
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        to: Option<String>,
    },
    /// The data file: where it is, synced folders, conflicts
    #[command(subcommand, visible_alias = "archivio")]
    Data(crate::data::DataCmd),
    /// Whether a new version of CashCraft is out (asks GitHub; installs nothing)
    #[command(visible_alias = "aggiornamenti")]
    Updates,
    /// List the available operations (the same as in the MCP server)
    Tools,
    /// Run an operation with JSON arguments, e.g.: call list_transactions '{"limit":5}'
    Call { tool: String, args: Option<String> },
}

#[derive(Args, Debug, Default)]
pub struct ColumnArgs {
    /// Invert the sign of the amounts (e.g. card statements with positive expenses)
    #[arg(long)]
    invert: bool,
    /// Do not invert the sign, whatever is remembered for this layout
    #[arg(long, conflicts_with = "invert")]
    no_invert: bool,
    /// Which statement of an OFX file with several: number from 1, or account number
    #[arg(long)]
    statement: Option<String>,
    /// Decimal separator: ",", "." or "auto"
    #[arg(long)]
    decimals: Option<String>,
    /// Order of the dates: dmy, mdy, ymd or auto
    #[arg(long)]
    dates: Option<String>,
    /// Start from the detected columns, and remember nothing
    #[arg(long)]
    no_saved: bool,
    /// Date column (name, or number from 1)
    #[arg(long)]
    date_col: Option<String>,
    /// Signed amount column
    #[arg(long)]
    amount_col: Option<String>,
    /// Money-in column
    #[arg(long)]
    credit_col: Option<String>,
    /// Money-out column
    #[arg(long)]
    debit_col: Option<String>,
    /// Description column
    #[arg(long)]
    desc_col: Option<String>,
    /// Payee column
    #[arg(long)]
    payee_col: Option<String>,
}

impl ColumnArgs {
    fn put(&self, m: &mut Map<String, Value>) {
        if self.invert || self.no_invert {
            m.insert("invert".into(), json!(self.invert));
        }
        m.insert("use_saved".into(), json!(!self.no_saved));
        for (k, v) in [
            ("date_column", &self.date_col),
            ("amount_column", &self.amount_col),
            ("credit_column", &self.credit_col),
            ("debit_column", &self.debit_col),
            ("description_column", &self.desc_col),
            ("payee_column", &self.payee_col),
            ("statement", &self.statement),
            ("decimal_separator", &self.decimals),
            ("date_format", &self.dates),
        ] {
            if let Some(v) = v {
                m.insert(k.into(), json!(v));
            }
        }
    }
}

#[derive(Subcommand, Debug)]
pub enum AccountsCmd {
    /// List the accounts with their balance
    List {
        #[arg(long)]
        all: bool,
    },
    /// Create an account
    Add {
        name: String,
        /// bank, cash, credit_card, savings, investment, loan
        #[arg(long, default_value = "bank")]
        kind: String,
        #[arg(long, allow_hyphen_values = true, default_value = "0")]
        opening: String,
        #[arg(long)]
        iban: Option<String>,
        /// Three-letter code
        #[arg(long, default_value = "EUR")]
        currency: String,
    },
    /// Change the currency of an account, amounts unchanged
    Currency {
        account: String,
        currency: String,
        /// Even if it changes reconciled transactions: their reconciliation no longer counts them
        #[arg(long)]
        unreconcile: bool,
    },
    /// Delete an account and its transactions
    Delete { account: String },
    /// What investment accounts are worth, what was put in and what they gained
    Values {
        /// One account (default: every investment account)
        account: Option<String>,
    },
    /// Write down what an investment account is worth at the end of a day
    Value {
        account: String,
        value: String,
        /// Default: today
        #[arg(long)]
        date: Option<String>,
        /// Even if it changes reconciled transactions: their reconciliation no longer counts them
        #[arg(long)]
        unreconcile: bool,
    },
    /// Delete the value of an investment account on a day
    Unvalue {
        account: String,
        date: String,
        /// Even if it changes reconciled transactions: their reconciliation no longer counts them
        #[arg(long)]
        unreconcile: bool,
    },
    /// Set the minimum balance the forecast warns about; without an amount, take it away
    #[command(visible_alias = "minimo")]
    Minimum {
        account: String,
        #[arg(allow_hyphen_values = true)]
        amount: Option<String>,
    },
    /// Say which account pays a credit card, so that the forecast counts its debits; without an account, none
    #[command(visible_alias = "addebito")]
    PaidFrom {
        card: String,
        account: Option<String>,
        /// Day of the month the statement closes (default: the last day)
        #[arg(long)]
        closing_day: Option<i64>,
        /// Day of the month of the debit, the first after the closing (default 15)
        #[arg(long)]
        debit_day: Option<i64>,
    },
}

#[derive(Subcommand, Debug)]
pub enum TxCmd {
    /// List transactions
    List {
        #[arg(long, short)]
        account: Option<String>,
        #[arg(long, short)]
        category: Option<String>,
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        to: Option<String>,
        #[arg(long, short)]
        search: Option<String>,
        /// Only with this tag
        #[arg(long)]
        tag: Option<String>,
        #[arg(long)]
        uncategorized: bool,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Record a transaction (negative amount = money out)
    Add {
        #[arg(long, short)]
        account: String,
        #[arg(long, allow_hyphen_values = true)]
        amount: String,
        #[arg(long, short)]
        payee: String,
        #[arg(long)]
        date: Option<String>,
        #[arg(long, short)]
        category: Option<String>,
        #[arg(long)]
        memo: Option<String>,
        /// Tags separated by commas
        #[arg(long)]
        tags: Option<String>,
        #[arg(long)]
        cleared: bool,
        /// Repeat it: every how many units (the next ones are scheduled from one period later)
        #[arg(long)]
        every: Option<i64>,
        /// Repeat it: day, week, month or year (default month)
        #[arg(long)]
        unit: Option<String>,
        /// End the repetition: the last day it may fall on
        #[arg(long)]
        until: Option<String>,
        /// End the repetition after this many times in all, the first included
        #[arg(long)]
        times: Option<i64>,
    },
    /// Change a transaction
    Edit {
        id: i64,
        #[arg(long, allow_hyphen_values = true)]
        amount: Option<String>,
        #[arg(long)]
        payee: Option<String>,
        #[arg(long)]
        date: Option<String>,
        /// Category ("" removes it)
        #[arg(long)]
        category: Option<String>,
        #[arg(long)]
        memo: Option<String>,
        /// Tags separated by commas, instead of those it has ("" removes them)
        #[arg(long)]
        tags: Option<String>,
        #[arg(long)]
        cleared: Option<bool>,
        /// Change it even if it is reconciled: its reconciliation no longer counts it
        #[arg(long)]
        unreconcile: bool,
    },
    /// One transaction: what the bank wrote, and the rules that set something of it
    Show { id: i64 },
    /// List the tags
    Tags,
    /// Delete a transaction
    Delete {
        id: i64,
        /// Delete it even if it is reconciled: its reconciliation no longer counts it
        #[arg(long)]
        unreconcile: bool,
    },
    /// Turn a transaction into a transfer with another account
    ToTransfer {
        id: i64,
        /// The other account (name or id)
        account: String,
        /// Transaction to join as the other side
        #[arg(long, conflicts_with = "no_match")]
        join: Option<i64>,
        /// Add the other side even if some transactions match
        #[arg(long)]
        no_match: bool,
        /// Even if it changes reconciled transactions: their reconciliation no longer counts them
        #[arg(long)]
        unreconcile: bool,
    },
    /// List what may be the other side of a transaction in another account
    Matches { id: i64, account: String },
    /// Separate a transfer into two transactions
    Separate {
        id: i64,
        /// Remove the other side
        #[arg(long)]
        drop_other: bool,
        /// Even if it changes reconciled transactions: their reconciliation no longer counts them
        #[arg(long)]
        unreconcile: bool,
    },
}

#[derive(Args, Debug)]
pub struct StartArgs {
    account: String,
    /// The statement (CSV, Excel, OFX, card PDF): its lines are matched with the transactions
    #[arg(long)]
    file: Option<PathBuf>,
    /// Day of the statement (default: the one the file states)
    #[arg(long)]
    date: Option<String>,
    /// Balance on the statement as the books have it, a card's debt negative (default: the one the file states)
    #[arg(long, allow_hyphen_values = true)]
    balance: Option<String>,
    #[command(flatten)]
    cols: ColumnArgs,
}

#[derive(Subcommand, Debug)]
pub enum ReconcileCmd {
    /// Start reconciling an account: the day and balance of the statement, typed or read from its file
    Start(Box<StartArgs>),
    /// The balances, the lines of the statement and what they may be
    Show { id: i64 },
    /// Match lines with transactions: pairs such as 3=41,5=42
    Match {
        id: i64,
        #[arg(required_unless_present = "exact")]
        pairs: Option<String>,
        /// Every line whose own transaction is there (exact)
        #[arg(long)]
        exact: bool,
    },
    /// Undo matches of lines
    Unmatch { id: i64, lines: String },
    /// Add lines missing in the books
    Add { id: i64, lines: String },
    /// Tick transactions the statement shows: they join the reconciliation, cleared; or untick them
    Clear {
        id: i64,
        transactions: String,
        /// Untick them
        #[arg(long)]
        not: bool,
    },
    /// Record the difference as one transaction on the statement's day, so that it can be finished
    Difference {
        id: i64,
        #[arg(long, short)]
        category: Option<String>,
        /// Default: "Balance adjustment"
        #[arg(long, short)]
        payee: Option<String>,
        #[arg(long, short)]
        memo: Option<String>,
    },
    /// Bring an account to a counted balance, such as cash: the difference is recorded and the account reconciled
    Adjust {
        #[arg(long, short)]
        account: String,
        /// The balance counted
        #[arg(long, short, allow_hyphen_values = true)]
        balance: String,
        /// Default: today
        #[arg(long, short)]
        date: Option<String>,
        #[arg(long, short)]
        category: Option<String>,
        /// Default: "Balance adjustment"
        #[arg(long, short)]
        payee: Option<String>,
        #[arg(long, short)]
        memo: Option<String>,
    },
    /// Finish a reconciliation whose difference is zero: its transactions are locked
    Finish { id: i64 },
    /// Discard an open reconciliation, or undo the last finished one of its account
    Undo { id: i64 },
    /// List the reconciliations
    List {
        #[arg(long, short)]
        account: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum CardsCmd {
    /// List the imported card statements
    Statements,
    /// List the bank transactions that may pay a statement
    Payments,
    /// Make a bank transaction the payment of a statement: a transfer to the card
    Link {
        statement: i64,
        transaction: i64,
        /// The card's own line of the payment, if it is there (default: its side is added)
        #[arg(long)]
        join: Option<i64>,
        /// Even if it changes reconciled transactions: their reconciliation no longer counts them
        #[arg(long)]
        unreconcile: bool,
    },
    /// Undo `link`
    Unlink {
        statement: i64,
        /// Even if it changes reconciled transactions: their reconciliation no longer counts them
        #[arg(long)]
        unreconcile: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum ColumnsCmd {
    /// List them
    List,
    /// Forget those of a layout, or of all
    Forget {
        #[arg(required_unless_present = "all")]
        id: Option<i64>,
        #[arg(long, conflicts_with = "id")]
        all: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum CatCmd {
    /// List the categories
    List,
    /// Create a category ("Parent:Child")
    Add {
        path: String,
        #[arg(long)]
        income: bool,
    },
    /// Delete a category (its transactions stay)
    Delete { category: String },
}

#[derive(Subcommand, Debug)]
pub enum BudgetCmd {
    /// Budget of a month (YYYY-MM)
    Status { month: Option<String> },
    /// Set the monthly budget of a category (0 removes it)
    Set { category: String, amount: String },
}

#[derive(Subcommand, Debug)]
pub enum EnvelopeCmd {
    /// The envelopes of a month (YYYY-MM) and what is to be assigned
    List { month: Option<String> },
    /// Add an envelope
    Add {
        name: String,
        /// Its categories, separated by commas
        #[arg(long)]
        categories: Option<String>,
        /// When it ends a month below zero: carry (default) or next_month
        #[arg(long)]
        overspending: Option<String>,
        /// The categories are in it from this month, YYYY-MM (default: this month)
        #[arg(long)]
        month: Option<String>,
    },
    /// Change an envelope
    Edit {
        envelope: String,
        #[arg(long)]
        name: Option<String>,
        /// Its categories, separated by commas, in place of those it has; "" removes them
        #[arg(long)]
        categories: Option<String>,
        /// carry or next_month
        #[arg(long)]
        overspending: Option<String>,
        /// The categories change from this month, YYYY-MM (default: this month); the months before keep theirs
        #[arg(long)]
        month: Option<String>,
    },
    /// Delete an envelope (undo brings it back)
    Delete {
        envelope: String,
        /// The month whose changes list the deletion, YYYY-MM (default: this month)
        #[arg(long)]
        month: Option<String>,
    },
    /// Set the amount assigned to an envelope in a month
    Assign {
        envelope: String,
        amount: String,
        /// YYYY-MM (default: this month)
        #[arg(long)]
        month: Option<String>,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Move money from one envelope to another in a month
    Move {
        from: String,
        to: String,
        amount: String,
        /// YYYY-MM (default: this month)
        #[arg(long)]
        month: Option<String>,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Assign to each envelope the monthly budgets of its categories
    FromBudgets {
        /// YYYY-MM (default: this month)
        #[arg(long)]
        month: Option<String>,
    },
    /// Undo a change (default: the last one)
    Undo { change: Option<i64> },
    /// Show or change the mode of the budget (monthly or envelopes) and the first month of the envelopes
    Settings {
        #[arg(long)]
        mode: Option<String>,
        /// YYYY-MM
        #[arg(long)]
        start: Option<String>,
        /// Start later even if money assigned before stops counting
        #[arg(long)]
        confirm: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum RulesCmd {
    /// List the rules
    List,
    /// Add a rule: keywords separated by | and a category, or the options
    Add {
        keywords: Option<String>,
        category: Option<String>,
        /// Categorize like this transaction; the rule goes first
        #[arg(long)]
        like: Option<i64>,
        /// Before the other rules
        #[arg(long, conflicts_with = "last")]
        first: bool,
        /// After the other rules
        #[arg(long)]
        last: bool,
        #[command(flatten)]
        rule: RuleArgs,
    },
    /// Change a rule ("" removes a condition)
    Edit {
        id: i64,
        #[command(flatten)]
        rule: RuleArgs,
    },
    /// Move a rule: first, up, down or last
    Move { id: i64, to: String },
    /// Which transactions a rule matches; nothing is saved
    Test {
        keywords: Option<String>,
        /// Start from this transaction
        #[arg(long, conflicts_with = "id")]
        like: Option<i64>,
        /// Start from this rule
        #[arg(long)]
        id: Option<i64>,
        #[arg(long, default_value_t = 10)]
        limit: usize,
        #[command(flatten)]
        rule: RuleArgs,
    },
    /// Delete a rule
    Delete { id: i64 },
    /// What apply would change
    Preview {
        #[command(flatten)]
        scope: ScopeArgs,
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
    /// Apply the rules to transactions without a category
    Apply {
        #[command(flatten)]
        scope: ScopeArgs,
        /// Token of a preview: refused if the changes would be others by now
        #[arg(long)]
        token: Option<String>,
    },
    /// Undo the last apply, by its number (without it, says which it is)
    Undo { run: Option<i64> },
}

#[derive(Args, Debug, Default)]
pub struct ScopeArgs {
    /// Also transactions with a category: tags, payees, and the categories that rules set
    #[arg(long)]
    all: bool,
    /// With --all, also the categories and payees set by hand
    #[arg(long, requires = "all")]
    overwrite: bool,
}

impl ScopeArgs {
    fn pairs(&self) -> [(&'static str, Option<Value>); 2] {
        [("scope", v(if self.all { "all" } else { "uncategorized" })), ("overwrite", v(self.overwrite))]
    }
}

#[derive(Args, Debug, Default)]
pub struct RuleArgs {
    /// Text in the payee or the notes: keywords separated by |, or a regular expression
    #[arg(long = "text")]
    text: Option<String>,
    /// Text in the payee
    #[arg(long)]
    payee: Option<String>,
    /// Text in the notes
    #[arg(long)]
    memo: Option<String>,
    /// The texts are regular expressions (--regex=false: keywords)
    #[arg(long, num_args = 0..=1, default_missing_value = "true", require_equals = true)]
    regex: Option<bool>,
    /// Smallest amount, whatever the sign
    #[arg(long)]
    min: Option<String>,
    /// Largest amount
    #[arg(long)]
    max: Option<String>,
    /// any, in or out
    #[arg(long)]
    sign: Option<String>,
    /// Only transactions of this account
    #[arg(long)]
    account: Option<String>,
    /// Category to give
    #[arg(long = "category")]
    into: Option<String>,
    /// Tags to give, separated by commas
    #[arg(long)]
    tags: Option<String>,
    /// New payee; with --regex $1 is what the first group matched
    #[arg(long)]
    rename: Option<String>,
}

impl RuleArgs {
    fn json(&self, keywords: &Option<String>, category: &Option<String>, others: &[(&str, Option<Value>)]) -> Value {
        let mut all = vec![
            ("keywords", o(if keywords.is_some() { keywords } else { &self.text })),
            ("payee", o(&self.payee)),
            ("memo", o(&self.memo)),
            ("regex", self.regex.map(|r| json!(r))),
            ("min_amount", o(&self.min)),
            ("max_amount", o(&self.max)),
            ("sign", o(&self.sign)),
            ("account", o(&self.account)),
            ("category", o(if category.is_some() { category } else { &self.into })),
            ("tags", o(&self.tags)),
            ("rename_payee", o(&self.rename)),
        ];
        all.extend_from_slice(others);
        args(&all)
    }
}

#[derive(Subcommand, Debug)]
pub enum ReportCmd {
    /// Totals by category (default: current month)
    Categories {
        #[arg(long)]
        month: Option<String>,
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        to: Option<String>,
    },
    /// Income and expenses by month
    Monthly {
        #[arg(long, default_value_t = 12)]
        months: u32,
    },
    /// Net worth
    Networth {
        #[arg(long, default_value_t = 12)]
        months: u32,
    },
    /// Balance of one account at the end of each month
    Account {
        /// Account: numeric id or name
        account: String,
        /// How many months; 0: every month since the first transaction
        #[arg(long, default_value_t = 12)]
        months: u32,
    },
}

#[derive(Args, Debug)]
pub struct SchedAdd {
    /// Id of the transaction to start from; the other options change what they name
    #[arg(long)]
    pub from_transaction: Option<i64>,
    #[arg(long, short)]
    pub account: Option<String>,
    #[arg(long, allow_hyphen_values = true)]
    pub amount: Option<String>,
    #[arg(long, short)]
    pub payee: Option<String>,
    #[arg(long)]
    pub next: Option<String>,
    #[arg(long, default_value_t = 1)]
    pub every: i64,
    /// day, week, month, year
    #[arg(long, default_value = "month")]
    pub unit: String,
    /// The last day it may fall on
    #[arg(long)]
    pub until: Option<String>,
    /// How many times in all from the next date, instead of --until
    #[arg(long)]
    pub times: Option<i64>,
    #[arg(long, short)]
    pub category: Option<String>,
    #[arg(long)]
    pub memo: Option<String>,
    #[arg(long)]
    pub to_account: Option<String>,
}

#[derive(Args, Debug)]
pub struct SchedEdit {
    /// Id of the scheduled transaction, from `scheduled list`
    pub id: i64,
    #[arg(long, short)]
    pub account: Option<String>,
    #[arg(long, allow_hyphen_values = true)]
    pub amount: Option<String>,
    #[arg(long, short)]
    pub payee: Option<String>,
    #[arg(long)]
    pub next: Option<String>,
    #[arg(long)]
    pub every: Option<i64>,
    /// day, week, month, year
    #[arg(long)]
    pub unit: Option<String>,
    /// The last day it may fall on
    #[arg(long, conflicts_with = "forever")]
    pub until: Option<String>,
    /// How many times in all from the next date, instead of --until
    #[arg(long, conflicts_with = "forever")]
    pub times: Option<i64>,
    /// Take the end away: it repeats for ever
    #[arg(long)]
    pub forever: bool,
    #[arg(long, short)]
    pub category: Option<String>,
    #[arg(long)]
    pub memo: Option<String>,
    /// Make it a transfer to this account; "" makes a transfer an ordinary transaction
    #[arg(long)]
    pub to_account: Option<String>,
}

#[derive(Subcommand, Debug)]
pub enum SchedCmd {
    /// List the scheduled transactions
    List,
    /// Add a recurring transaction, or a transfer with --to-account; with --from-transaction, start
    /// from a transaction in the register (the next date is one period after it)
    Add(Box<SchedAdd>),
    /// Change a scheduled transaction from its next date on; only the options given change
    Edit(Box<SchedEdit>),
    /// Delete a scheduled transaction
    Delete { id: i64 },
    /// Record the scheduled transactions that are due
    Post {
        #[arg(long)]
        until: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum LedgerCmd {
    /// List the chart of accounts with the balances
    Accounts,
    /// Add an account to the chart (income and expense accounts are categories)
    Add {
        name: String,
        /// asset, liability, equity, income, expense (default: that of the parent)
        #[arg(long)]
        class: Option<String>,
        /// Account above it: code, id, path or name
        #[arg(long)]
        parent: Option<String>,
        #[arg(long)]
        code: Option<String>,
        #[arg(long)]
        currency: Option<String>,
    },
    /// Rename an account added by hand
    Rename { account: String, name: String },
    /// Delete an account added by hand, when nothing is on it
    Remove { account: String },
    /// Give a posting of an entry another category (none: uncategorized)
    Categorize { posting_id: i64, category: Option<String> },
    /// Post an entry; debits (positive) and credits (negative) must be equal
    Post {
        /// "Account=amount", at least twice
        #[arg(long = "line", short, required = true)]
        lines: Vec<String>,
        #[arg(long, short)]
        payee: Option<String>,
        #[arg(long)]
        date: Option<String>,
        #[arg(long)]
        memo: Option<String>,
    },
    /// Show an entry
    Show { id: i64 },
    /// List the entries, newest first
    Entries {
        #[arg(long, short)]
        account: Option<String>,
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        to: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
        /// How many to skip
        #[arg(long, default_value_t = 0)]
        offset: usize,
    },
    /// Delete an entry, every side of it
    Delete {
        id: i64,
        /// Even if it changes reconciled transactions: their reconciliation no longer counts them
        #[arg(long)]
        unreconcile: bool,
    },
    /// Trial balance, up to a date
    #[command(visible_alias = "bilancio")]
    TrialBalance {
        #[arg(long)]
        date: Option<String>,
    },
    /// Check that the books are sound
    Verify,
}

/// Postings written as "Account=amount".
fn posting_args(lines: &[String]) -> Result<Value> {
    lines
        .iter()
        .map(|l| {
            let (account, amount) = l
                .rsplit_once('=')
                .ok_or_else(|| anyhow!(trf("\"{line}\" is not written as Account=amount", &[("line", l)])))?;
            Ok(json!({"account": account, "amount": amount}))
        })
        .collect()
}

pub(crate) fn args(pairs: &[(&str, Option<Value>)]) -> Value {
    let mut m = Map::new();
    for (k, v) in pairs {
        if let Some(v) = v {
            m.insert(k.to_string(), v.clone());
        }
    }
    Value::Object(m)
}

pub(crate) fn o(s: &Option<String>) -> Option<Value> {
    s.as_ref().map(|v| json!(v))
}

/// A field of a JSON object, or null.
pub(crate) fn field<'a>(v: &'a Value, key: &str) -> &'a Value {
    v.get(key).unwrap_or(&Value::Null)
}

pub(crate) fn v<T: serde::Serialize>(x: T) -> Option<Value> {
    Some(json!(x))
}

/// How the data file is open.
pub enum Guard {
    /// Where it is.
    Open(Home, PathBuf),
    Shared(Shared),
}

impl Guard {
    /// Runs an operation. On a shared file it is on what others wrote, and what it changed goes out; nothing is held
    /// when it returns.
    fn call(&self, db: &Db, tool: &str, a: &Value) -> Result<Value> {
        let Guard::Shared(shared) = self else { return ops::call(db, tool, a, None) };
        let (done, notices) = store::around(shared, || ops::call(db, tool, a, None))?;
        for n in notices {
            eprintln!("! {n}");
        }
        done
    }
}

pub fn run(db: &Db, guard: &Guard, cmd: Cmd, as_json: bool) -> Result<()> {
    let (tool, a): (&str, Value) = match cmd {
        Cmd::Mcp { automation_read_root, automation_write_root } => {
            // Agents get English, whatever the language of the interface.
            return with_lang(Lang::En, || {
                let roots = ops::Roots::new(&automation_read_root, &automation_write_root)?;
                crate::mcp::serve(db, guard, &roots)
            });
        }
        // Answered before the data file is opened.
        Cmd::Data(_) | Cmd::Updates => return Ok(()),
        Cmd::Tools => {
            for t in ops::tools() {
                println!("{:<22} {}", t.name, t.description);
            }
            return Ok(());
        }
        Cmd::Call { tool, args } => {
            let a: Value = match args {
                Some(s) => serde_json::from_str(&s)
                    .map_err(|e| anyhow!(trf("the JSON arguments are not valid: {error}", &[("error", &e)])))?,
                None => json!({}),
            };
            let r = guard.call(db, &tool, &a)?;
            println!("{}", serde_json::to_string_pretty(&r)?);
            return Ok(());
        }
        Cmd::Accounts(c) => match c {
            AccountsCmd::List { all } => ("list_accounts", args(&[("include_archived", v(all))])),
            AccountsCmd::Add { name, kind, opening, iban, currency } => (
                "create_account",
                args(&[
                    ("name", v(name)),
                    ("kind", v(kind)),
                    ("opening_balance", v(opening)),
                    ("iban", o(&iban)),
                    ("currency", v(currency)),
                ]),
            ),
            AccountsCmd::Currency { account, currency, unreconcile } => (
                "set_account_currency",
                args(&[
                    ("account", v(account)),
                    ("currency", v(currency)),
                    ("unreconcile", unreconcile.then_some(json!(true))),
                ]),
            ),
            AccountsCmd::Delete { account } => ("delete_account", args(&[("account", v(account))])),
            AccountsCmd::Values { account } => ("list_valuations", args(&[("account", o(&account))])),
            AccountsCmd::Value { account, value, date, unreconcile } => (
                "record_valuation",
                args(&[
                    ("account", v(account)),
                    ("value", v(value)),
                    ("date", o(&date)),
                    ("unreconcile", unreconcile.then_some(json!(true))),
                ]),
            ),
            AccountsCmd::Unvalue { account, date, unreconcile } => (
                "delete_valuation",
                args(&[
                    ("account", v(account)),
                    ("date", v(date)),
                    ("unreconcile", unreconcile.then_some(json!(true))),
                ]),
            ),
            AccountsCmd::Minimum { account, amount } => {
                ("set_minimum_balance", args(&[("account", v(account)), ("minimum", o(&amount))]))
            }
            AccountsCmd::PaidFrom { card, account, closing_day, debit_day } => (
                "set_card_payment",
                args(&[
                    ("card", v(card)),
                    ("account", o(&account)),
                    ("closing_day", closing_day.map(|d| json!(d))),
                    ("debit_day", debit_day.map(|d| json!(d))),
                ]),
            ),
        },
        Cmd::Tx(c) => match c {
            TxCmd::List { account, category, from, to, search, tag, uncategorized, limit } => (
                "list_transactions",
                args(&[
                    ("account", o(&account)),
                    ("category", o(&category)),
                    ("from", o(&from)),
                    ("to", o(&to)),
                    ("search", o(&search)),
                    ("tag", o(&tag)),
                    ("uncategorized", v(uncategorized)),
                    ("limit", v(limit)),
                ]),
            ),
            TxCmd::Add { account, amount, payee, date, category, memo, tags, cleared, every, unit, until, times } => (
                "add_transaction",
                args(&[
                    ("account", v(account)),
                    ("amount", v(amount)),
                    ("payee", v(payee)),
                    ("date", o(&date)),
                    ("category", o(&category)),
                    ("memo", o(&memo)),
                    ("tags", o(&tags)),
                    ("cleared", v(cleared)),
                    ("every", every.map(|e| json!(e))),
                    ("unit", o(&unit)),
                    ("until", o(&until)),
                    ("times", times.map(|n| json!(n))),
                ]),
            ),
            TxCmd::Edit { id, amount, payee, date, category, memo, tags, cleared, unreconcile } => (
                "update_transaction",
                args(&[
                    ("id", v(id)),
                    ("amount", o(&amount)),
                    ("payee", o(&payee)),
                    ("date", o(&date)),
                    ("category", o(&category)),
                    ("memo", o(&memo)),
                    ("tags", o(&tags)),
                    ("cleared", cleared.map(|c| json!(c))),
                    ("unreconcile", unreconcile.then_some(json!(true))),
                ]),
            ),
            TxCmd::Show { id } => ("get_transaction", args(&[("id", v(id))])),
            TxCmd::Tags => ("list_tags", json!({})),
            TxCmd::Delete { id, unreconcile } => {
                ("delete_transaction", args(&[("id", v(id)), ("unreconcile", unreconcile.then_some(json!(true)))]))
            }
            TxCmd::ToTransfer { id, account, join, no_match, unreconcile } => (
                "turn_into_transfer",
                args(&[
                    ("id", v(id)),
                    ("account", v(account)),
                    ("match", if no_match { v("none") } else { join.map(|j| json!(j)) }),
                    ("unreconcile", unreconcile.then_some(json!(true))),
                ]),
            ),
            TxCmd::Matches { id, account } => ("transfer_candidates", args(&[("id", v(id)), ("account", v(account))])),
            TxCmd::Separate { id, drop_other, unreconcile } => (
                "separate_transfer",
                args(&[
                    ("id", v(id)),
                    ("keep_other", v(!drop_other)),
                    ("unreconcile", unreconcile.then_some(json!(true))),
                ]),
            ),
        },
        Cmd::Transfer { from, to, amount, date, memo, every, unit, until, times } => (
            "add_transfer",
            args(&[
                ("from", v(from)),
                ("to", v(to)),
                ("amount", v(amount)),
                ("date", o(&date)),
                ("memo", o(&memo)),
                ("every", every.map(|e| json!(e))),
                ("unit", o(&unit)),
                ("until", o(&until)),
                ("times", times.map(|n| json!(n))),
            ]),
        ),
        Cmd::Import { file, account, dry_run, allow_mismatch, any_account, skip_rows, add_rows, cols } => {
            let mut m = Map::new();
            m.insert("path".into(), json!(file));
            m.insert("account".into(), json!(account));
            m.insert("dry_run".into(), json!(dry_run));
            m.insert("allow_mismatch".into(), json!(allow_mismatch));
            m.insert("any_account".into(), json!(any_account));
            for (k, v) in [("skip_rows", skip_rows), ("add_rows", add_rows)] {
                m.extend(v.map(|v| (k.to_string(), json!(v))));
            }
            cols.put(&mut m);
            ("import_csv", Value::Object(m))
        }
        Cmd::Preview { file, limit, account, cols } => {
            let mut m = Map::new();
            m.insert("path".into(), json!(file));
            m.insert("limit".into(), json!(limit));
            m.extend(account.map(|a| ("account".to_string(), json!(a))));
            cols.put(&mut m);
            ("preview_csv", Value::Object(m))
        }
        Cmd::Columns(ColumnsCmd::List) => ("list_saved_columns", json!({})),
        Cmd::Columns(ColumnsCmd::Forget { id, all }) => {
            ("forget_saved_columns", args(&[("id", id.map(|i| json!(i))), ("all", v(all))]))
        }
        Cmd::Cards(c) => match c {
            CardsCmd::Statements => ("list_card_statements", json!({})),
            CardsCmd::Payments => ("propose_card_payments", json!({})),
            CardsCmd::Link { statement, transaction, join, unreconcile } => (
                "link_card_payment",
                args(&[
                    ("statement_id", v(statement)),
                    ("transaction_id", v(transaction)),
                    ("join", join.map(|j| json!(j))),
                    ("unreconcile", unreconcile.then_some(json!(true))),
                ]),
            ),
            CardsCmd::Unlink { statement, unreconcile } => (
                "unlink_card_payment",
                args(&[("statement_id", v(statement)), ("unreconcile", unreconcile.then_some(json!(true)))]),
            ),
        },
        Cmd::Reconcile(c) => match c {
            ReconcileCmd::Start(start) => {
                let StartArgs { account, file, date, balance, cols } = *start;
                let mut m = Map::new();
                m.insert("account".into(), json!(account));
                m.extend(file.map(|f| ("path".to_string(), json!(f))));
                m.extend(date.map(|d| ("date".to_string(), json!(d))));
                m.extend(balance.map(|b| ("balance".to_string(), json!(b))));
                cols.put(&mut m);
                ("start_reconciliation", Value::Object(m))
            }
            ReconcileCmd::Show { id } => ("preview_reconciliation", args(&[("id", v(id)), ("limit", v(100_000))])),
            ReconcileCmd::Match { id, pairs, exact } => {
                let pairs = match (pairs, exact) {
                    (Some(p), false) => p,
                    _ => {
                        let seen = guard.call(db, "preview_reconciliation", &json!({"id": id, "limit": 100_000}))?;
                        let lines = field(&seen, "lines").as_array().cloned().unwrap_or_default();
                        let exact: Vec<String> = lines
                            .iter()
                            .filter(|l| field(l, "exact").is_object())
                            .map(|l| format!("{}={}", st(field(l, "line")), st(field(field(l, "exact"), "id"))))
                            .collect();
                        if exact.is_empty() {
                            bail!(tr("no line has its own transaction to match"));
                        }
                        exact.join(",")
                    }
                };
                ("match_reconciliation", args(&[("id", v(id)), ("pairs", v(pairs))]))
            }
            ReconcileCmd::Unmatch { id, lines } => {
                ("unmatch_reconciliation", args(&[("id", v(id)), ("lines", v(lines))]))
            }
            ReconcileCmd::Add { id, lines } => {
                ("add_reconciliation_lines", args(&[("id", v(id)), ("lines", v(lines))]))
            }
            ReconcileCmd::Clear { id, transactions, not } => (
                "clear_reconciliation_transactions",
                args(&[("id", v(id)), ("transactions", v(transactions)), ("cleared", v(!not))]),
            ),
            ReconcileCmd::Difference { id, category, payee, memo } => (
                "record_reconciliation_difference",
                args(&[("id", v(id)), ("category", o(&category)), ("payee", o(&payee)), ("memo", o(&memo))]),
            ),
            ReconcileCmd::Adjust { account, balance, date, category, payee, memo } => (
                "adjust_balance",
                args(&[
                    ("account", v(account)),
                    ("balance", v(balance)),
                    ("date", o(&date)),
                    ("category", o(&category)),
                    ("payee", o(&payee)),
                    ("memo", o(&memo)),
                ]),
            ),
            ReconcileCmd::Finish { id } => ("finish_reconciliation", args(&[("id", v(id))])),
            ReconcileCmd::Undo { id } => ("undo_reconciliation", args(&[("id", v(id))])),
            ReconcileCmd::List { account } => ("list_reconciliations", args(&[("account", o(&account))])),
        },
        Cmd::Categories(c) => match c {
            CatCmd::List => ("list_categories", json!({})),
            CatCmd::Add { path, income } => ("create_category", args(&[("path", v(path)), ("income", v(income))])),
            CatCmd::Delete { category } => ("delete_category", args(&[("category", v(category))])),
        },
        Cmd::Budget(c) => match c {
            BudgetCmd::Status { month } => ("budget_status", args(&[("month", o(&month))])),
            BudgetCmd::Set { category, amount } => {
                ("set_budget", args(&[("category", v(category)), ("monthly_amount", v(amount))]))
            }
        },
        Cmd::Envelopes(c) => match c {
            EnvelopeCmd::List { month } => ("list_envelopes", args(&[("month", o(&month))])),
            EnvelopeCmd::Add { name, categories, overspending, month } => (
                "add_envelope",
                args(&[
                    ("name", v(name)),
                    ("categories", o(&categories)),
                    ("overspending", o(&overspending)),
                    ("month", o(&month)),
                ]),
            ),
            EnvelopeCmd::Edit { envelope, name, categories, overspending, month } => (
                "edit_envelope",
                args(&[
                    ("envelope", v(envelope)),
                    ("name", o(&name)),
                    ("categories", o(&categories)),
                    ("overspending", o(&overspending)),
                    ("month", o(&month)),
                ]),
            ),
            EnvelopeCmd::Delete { envelope, month } => {
                ("delete_envelope", args(&[("envelope", v(envelope)), ("month", o(&month))]))
            }
            EnvelopeCmd::Assign { envelope, amount, month, reason } => (
                "assign_envelope",
                args(&[("envelope", v(envelope)), ("amount", v(amount)), ("month", o(&month)), ("reason", o(&reason))]),
            ),
            EnvelopeCmd::Move { from, to, amount, month, reason } => (
                "move_envelope_money",
                args(&[
                    ("from", v(from)),
                    ("to", v(to)),
                    ("amount", v(amount)),
                    ("month", o(&month)),
                    ("reason", o(&reason)),
                ]),
            ),
            EnvelopeCmd::FromBudgets { month } => ("assign_budgets", args(&[("month", o(&month))])),
            EnvelopeCmd::Undo { change } => ("undo_envelope_change", args(&[("change", change.map(|c| json!(c)))])),
            EnvelopeCmd::Settings { mode, start, confirm } => (
                "envelope_settings",
                args(&[("mode", o(&mode)), ("start", o(&start)), ("confirm", confirm.then_some(json!(true)))]),
            ),
        },
        Cmd::Rules(c) => match c {
            RulesCmd::List => ("list_rules", json!({})),
            RulesCmd::Add { keywords, category, like, first, last, rule } => {
                let place = if first { Some("first") } else { last.then_some("last") };
                let others = [("from_transaction", like.map(|i| json!(i))), ("position", place.map(|p| json!(p)))];
                ("add_rule", rule.json(&keywords, &category, &others))
            }
            RulesCmd::Edit { id, rule } => ("update_rule", rule.json(&None, &None, &[("id", v(id))])),
            RulesCmd::Move { id, to } => ("move_rule", args(&[("id", v(id)), ("position", v(to))])),
            RulesCmd::Test { keywords, like, id, limit, rule } => {
                let others =
                    [("from_transaction", like.map(|i| json!(i))), ("id", id.map(|i| json!(i))), ("limit", v(limit))];
                ("test_rule", rule.json(&keywords, &None, &others))
            }
            RulesCmd::Delete { id } => ("delete_rule", args(&[("id", v(id))])),
            RulesCmd::Preview { scope, limit } => {
                let [a, b] = scope.pairs();
                ("preview_rules", args(&[a, b, ("limit", v(limit))]))
            }
            RulesCmd::Apply { scope, token } => {
                let [a, b] = scope.pairs();
                ("apply_rules", args(&[a, b, ("token", o(&token))]))
            }
            RulesCmd::Undo { run } => ("undo_rules", args(&[("run", run.map(|r| json!(r)))])),
        },
        Cmd::Forecast { account, days } => {
            ("forecast", args(&[("account", o(&account)), ("days", days.map(|d| json!(d)))]))
        }
        Cmd::Report(c) => match c {
            ReportCmd::Categories { month, from, to } => {
                ("spending_by_category", args(&[("month", o(&month)), ("from", o(&from)), ("to", o(&to))]))
            }
            ReportCmd::Monthly { months } => ("monthly_summary", args(&[("months", v(months))])),
            ReportCmd::Networth { months } => ("net_worth", args(&[("months", v(months))])),
            ReportCmd::Account { account, months } => {
                ("account_history", args(&[("account", v(account)), ("months", v(months))]))
            }
        },
        Cmd::Scheduled(c) => match c {
            SchedCmd::List => ("list_scheduled", json!({})),
            SchedCmd::Add(add) => {
                let SchedAdd {
                    from_transaction,
                    account,
                    amount,
                    payee,
                    next,
                    every,
                    unit,
                    until,
                    times,
                    category,
                    memo,
                    to_account,
                } = *add;
                (
                    "add_scheduled",
                    args(&[
                        ("from_transaction", from_transaction.map(|id| json!(id))),
                        ("account", o(&account)),
                        ("amount", o(&amount)),
                        ("payee", o(&payee)),
                        ("next_date", o(&next)),
                        ("every", v(every)),
                        ("unit", v(unit)),
                        ("until", o(&until)),
                        ("times", times.map(|n| json!(n))),
                        ("category", o(&category)),
                        ("memo", o(&memo)),
                        ("to_account", o(&to_account)),
                    ]),
                )
            }
            SchedCmd::Edit(edit) => {
                let SchedEdit {
                    id,
                    account,
                    amount,
                    payee,
                    next,
                    every,
                    unit,
                    until,
                    times,
                    forever,
                    category,
                    memo,
                    to_account,
                } = *edit;
                let until = if forever { Some(json!("")) } else { o(&until) };
                (
                    "update_scheduled",
                    args(&[
                        ("id", v(id)),
                        ("account", o(&account)),
                        ("amount", o(&amount)),
                        ("payee", o(&payee)),
                        ("next_date", o(&next)),
                        ("every", every.map(|n| json!(n))),
                        ("unit", o(&unit)),
                        ("until", until),
                        ("times", times.map(|n| json!(n))),
                        ("category", o(&category)),
                        ("memo", o(&memo)),
                        ("to_account", o(&to_account)),
                    ]),
                )
            }
            SchedCmd::Delete { id } => ("delete_scheduled", args(&[("id", v(id))])),
            SchedCmd::Post { until } => ("post_scheduled", args(&[("until", o(&until))])),
        },
        Cmd::Invoices(c) => crate::sales::call_of(c),
        Cmd::Ledger(c) => match c {
            LedgerCmd::Accounts => ("list_ledger_accounts", json!({})),
            LedgerCmd::Add { name, class, parent, code, currency } => (
                "create_ledger_account",
                args(&[
                    ("name", v(name)),
                    ("class", o(&class)),
                    ("parent", o(&parent)),
                    ("code", o(&code)),
                    ("currency", o(&currency)),
                ]),
            ),
            LedgerCmd::Post { lines, payee, date, memo } => (
                "post_entry",
                args(&[
                    ("postings", Some(posting_args(&lines)?)),
                    ("payee", o(&payee)),
                    ("date", o(&date)),
                    ("memo", o(&memo)),
                ]),
            ),
            LedgerCmd::Show { id } => ("get_entry", args(&[("id", v(id))])),
            LedgerCmd::Entries { account, from, to, limit, offset } => (
                "list_entries",
                args(&[
                    ("ledger_account", o(&account)),
                    ("from", o(&from)),
                    ("to", o(&to)),
                    ("limit", v(limit)),
                    ("offset", v(offset)),
                ]),
            ),
            LedgerCmd::Rename { account, name } => {
                ("rename_ledger_account", args(&[("ledger_account", v(account)), ("name", v(name))]))
            }
            LedgerCmd::Remove { account } => ("delete_ledger_account", args(&[("ledger_account", v(account))])),
            LedgerCmd::Categorize { posting_id, category } => {
                ("set_posting_category", args(&[("posting_id", v(posting_id)), ("category", o(&category))]))
            }
            LedgerCmd::Delete { id, unreconcile } => {
                ("delete_entry", args(&[("id", v(id)), ("unreconcile", unreconcile.then_some(json!(true)))]))
            }
            LedgerCmd::TrialBalance { date } => ("trial_balance", args(&[("date", o(&date))])),
            LedgerCmd::Verify => ("verify_ledger", json!({})),
        },
        Cmd::Export { file, account, from, to } => {
            ("export_csv", args(&[("path", v(file)), ("account", o(&account)), ("from", o(&from)), ("to", o(&to))]))
        }
    };
    // A remembered sign is told before anything is written.
    if tool == "import_csv" && !as_json && a.get("dry_run") == Some(&json!(false)) {
        let seen = guard.call(db, "preview_csv", &a)?;
        for n in field(&seen, "notices").as_array().into_iter().flatten() {
            println!("! {}", st(n));
        }
    }
    let r = guard.call(db, tool, &a)?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&r)?);
    } else {
        print_human(tool, &r);
    }
    Ok(())
}

pub(crate) fn eur(v: &Value) -> String {
    v.as_f64().map(|f| fmt_eur((f * 100.0).round() as i64)).unwrap_or_default()
}

/// An exact amount of the ledger, written as in the language in use, with its currency.
fn exact(v: &Value, currency: &Value) -> String {
    let n = parse_amount_with(&st(v), Some(false)).map(fmt_plain).unwrap_or_else(|_| st(v));
    format!("{n} {}", st(currency))
}

fn print_envelopes(r: &Value) {
    let list = |k: &str| field(r, k).as_array().cloned().unwrap_or_default();
    println!("{}", trf("Envelopes of {month}", &[("month", &st(field(r, "month")))]));
    if field(r, "before_start").as_bool().unwrap_or(false) {
        println!("{}", trf("The envelopes start in {month}", &[("month", &st(field(r, "start")))]));
        return;
    }
    let tba = field(r, "to_be_assigned");
    let left = tba.as_f64().unwrap_or(0.0);
    let state = if left == 0.0 {
        tr("every euro has a job").to_string()
    } else if left < 0.0 {
        trf("over-assigned by {amount}", &[("amount", &eur(&json!(-left)))])
    } else {
        tr("still to assign").to_string()
    };
    println!("  {:<30} {:>12}  {state}", tr("To be assigned"), eur(tba));
    for (k, label) in [
        ("left_over", tr("Left from before")),
        ("income", tr("Income")),
        ("overspent_before", tr("Overspent last month")),
        ("outside", tr("Spent outside envelopes")),
        ("uncategorized", tr("Uncategorized")),
        ("assigned", tr("Assigned")),
    ] {
        if field(r, k).as_f64().unwrap_or(0.0) != 0.0 {
            println!("    {:<28} {:>12}", label, eur(field(r, k)));
        }
    }
    println!(
        "  {:<30} {:>12} {:>12} {:>12} {:>12}",
        head(tr("Envelope")),
        head(tr("Carried")),
        head(tr("Assigned")),
        head(tr("Spent")),
        head(tr("Available"))
    );
    for e in list("envelopes") {
        let over = field(&e, "available").as_f64().unwrap_or(0.0) < 0.0;
        println!(
            "  {:<30} {:>12} {:>12} {:>12} {:>12}{}",
            cut(&format!("{} {}", st(field(&e, "id")), st(field(&e, "name"))), 30),
            eur(field(&e, "carried")),
            eur(field(&e, "assigned")),
            eur(field(&e, "spent")),
            eur(field(&e, "available")),
            if over { format!("  {}", tr("overspent")) } else { String::new() }
        );
    }
    let outside = field(r, "outside").as_f64().unwrap_or(0.0) != 0.0;
    let loose = field(r, "uncategorized").as_f64().unwrap_or(0.0) != 0.0;
    if outside || loose {
        println!("{}", tr("! Some spending is in no envelope: give its categories an envelope, or a category to it."));
    }
    let other = field(r, "other_currencies").as_i64().unwrap_or(0);
    if other > 0 {
        println!("{}", trf("! {n} amounts in other currencies are not in the envelopes.", &[("n", &other)]));
    }
    let changes = list("changes");
    if !changes.is_empty() {
        println!("{}", tr("Changes"));
    }
    for c in changes {
        let undone =
            if field(&c, "undone").as_bool().unwrap_or(false) { format!(" ({})", tr("undone")) } else { String::new() };
        println!(
            "  {:>4}  {}  {}  {}{undone}",
            st(field(&c, "group_id")),
            st(field(&c, "made_at")),
            st(field(&c, "text")),
            st(field(&c, "reason"))
        );
    }
}

fn print_entry(e: &Value) {
    let when = if field(e, "opening").as_bool().unwrap_or(false) {
        tr("Opening balance").to_string()
    } else {
        date(field(e, "date"))
    };
    println!("{:>5}  {}  {}", st(field(e, "id")), when, st(field(e, "payee")));
    for p in field(e, "postings").as_array().into_iter().flatten() {
        println!(
            "  {:>5} {:<44} {:>20}",
            st(field(p, "id")),
            cut(&st(field(p, "account")), 44),
            exact(field(p, "amount"), field(p, "currency"))
        );
    }
}

fn statement_line(s: &Value) -> String {
    format!(
        "{:>4}  {:<20} {}  {}  {:>13}",
        st(field(s, "id")),
        cut(&st(field(s, "account")), 20),
        date(field(s, "closing_date")),
        date(field(s, "debit_date")),
        eur(field(s, "amount"))
    )
}

/// The dates and the totals of a card statement that was read.
fn print_statement(s: &Value) {
    let day = |k: &str| match field(s, k) {
        Value::Null => "—".to_string(),
        d => date(d),
    };
    let cards: Vec<String> = field(s, "cards").as_array().into_iter().flatten().map(st).collect();
    println!(
        "{}",
        trf(
            "Card statement {cards}: up to {closing}, debited on {debit}",
            &[("cards", &cards.join(", ")), ("closing", &day("closing_date")), ("debit", &day("debit_date"))]
        )
    );
    for c in field(s, "checks").as_array().into_iter().flatten() {
        let label = match st(field(c, "check")).as_str() {
            "purchases" => tr("Purchases"),
            "instalments" => tr("Instalments"),
            "debit" => tr("Amount debited"),
            _ => tr("Amount debited, on the first page"),
        };
        let mark = if field(c, "ok").as_bool().unwrap_or(false) { "✔" } else { "✖" };
        let said = match field(c, "expected") {
            Value::Null => "—".to_string(),
            v => exact(v, &json!("EUR")),
        };
        println!(
            "  {mark} {}",
            trf(
                "{what}: {said} on the statement, {read} read",
                &[("what", &label), ("said", &said), ("read", &exact(field(c, "found"), &json!("EUR")))]
            )
        );
    }
    let unread = count(field(s, "unread_rows"));
    if unread > 0 {
        println!("  ✖ {}", trn(unread, "{n} row could not be read", "{n} rows could not be read"));
    }
}

/// The statements of an OFX file, and the balance of the chosen one against the books.
fn print_ofx(ofx: &Value, balance: &Value) {
    for s in field(ofx, "statements").as_array().into_iter().flatten() {
        let mark = if field(s, "n") == field(ofx, "chosen") { "→" } else { " " };
        println!(
            "{mark} {:>2}  {:<8} {:<3}  {:>5}  {} – {}",
            st(field(s, "n")),
            st(field(s, "account")),
            st(field(s, "currency")),
            st(field(s, "transactions")),
            date(field(s, "first_date")),
            date(field(s, "last_date"))
        );
    }
    if !ofx.is_null() && field(ofx, "chosen").is_null() {
        println!("{}", tr("The file has several statements: choose one with --statement"));
    }
    if balance.is_null() {
        return;
    }
    let money = |k: &str| match field(balance, k) {
        Value::Null => "—".to_string(),
        v => st(v),
    };
    println!(
        "{}",
        trf(
            "Balance on {date}: {stated} on the statement, {books} in the books",
            &[("date", &date(field(balance, "date"))), ("stated", &money("stated")), ("books", &money("books"))]
        )
    );
}

/// Rows that may be in the books already.
fn print_likely(rows: &[Value]) {
    for l in rows {
        let reason = Reason::from_code(&st(field(l, "reason"))).map_or("", Reason::label);
        let reason = if field(l, "certain") == &json!(true) { tr("the same date, amount and payee") } else { reason };
        let line = format!(
            "{}  {}  {}  {} ({})",
            st(field(l, "row")),
            date(field(l, "date")),
            st(field(l, "payee")),
            eur(field(l, "amount")),
            reason
        );
        println!("{}", trf("It may be there already (--skip-rows or --add-rows): {line}", &[("line", &line)]));
        for t in field(l, "existing").as_array().into_iter().flatten() {
            let mark = if field(t, "id") == field(l, "proposed") { "→" } else { " " };
            println!(
                " {mark}{:>5}  {}  {:<40} {:>13}",
                st(field(t, "id")),
                date(field(t, "date")),
                cut(&st(field(t, "payee")), 40),
                eur(field(t, "amount"))
            );
        }
    }
}

/// What the bank takes back.
fn print_deletions(list: &Value) {
    for d in list.as_array().into_iter().flatten() {
        let t = field(d, "existing");
        let line = format!(
            "{} {} {} {}",
            st(field(t, "id")),
            date(field(t, "date")),
            st(field(t, "payee")),
            eur(field(t, "amount"))
        );
        println!(
            "! {}",
            trf("the bank deletes a transaction, do it by hand if it is right: {line}", &[("line", &line)])
        );
    }
}

/// What may pay the card statements.
fn print_payments(proposals: &[Value]) {
    for p in proposals {
        println!("{}", trf("Card statement {line}", &[("line", &statement_line(field(p, "statement")))]));
        let candidates = field(p, "candidates").as_array().cloned().unwrap_or_default();
        if candidates.is_empty() {
            println!("  {}", tr("no bank transaction matches"));
        }
        for t in candidates {
            println!(
                "  {:>5}  {}  {:<16} {:<30} {:>13}",
                st(field(&t, "id")),
                date(field(&t, "date")),
                cut(&st(field(&t, "account")), 16),
                cut(&st(field(&t, "payee")), 30),
                eur(field(&t, "amount"))
            );
            for l in field(&t, "card_lines").as_array().into_iter().flatten() {
                let line = format!(
                    "{} {} {} {} {}",
                    st(field(l, "id")),
                    date(field(l, "date")),
                    st(field(l, "payee")),
                    eur(field(l, "amount")),
                    st(field(l, "category"))
                );
                println!("         {}", trf("on the card, perhaps the same (--join): {line}", &[("line", &line)]));
            }
        }
    }
}

/// Imported lines that are sides of transfers, or may be.
fn print_transfers(result: &Value) {
    let line = |t: &Value| {
        format!(
            "{:>5}  {}  {:<40} {:>13}",
            st(field(t, "id")),
            date(field(t, "date")),
            cut(&st(field(t, "payee")), 40),
            eur(field(t, "amount"))
        )
    };
    for t in field(result, "adopted").as_array().into_iter().flatten() {
        println!("{}", trf("Side of a transfer that was there: {line}", &[("line", &line(t))]));
    }
    for m in field(result, "maybe_transfers").as_array().into_iter().flatten() {
        println!(
            "{}",
            trf(
                "It may be the side of a transfer (tx to-transfer --join): {line}",
                &[("line", &line(field(m, "transaction")))]
            )
        );
        for c in field(m, "candidates").as_array().into_iter().flatten() {
            println!("  {}", line(c));
        }
    }
}

/// The tags of a transaction, or what the rules give a row.
fn tags(t: &Value) -> String {
    let all: Vec<String> = field(t, "tags").as_array().into_iter().flatten().map(|x| format!("#{}", st(x))).collect();
    all.join(" ")
}

fn rule_numbers(v: &Value) -> String {
    let all: Vec<String> = field(v, "rules").as_array().into_iter().flatten().map(st).collect();
    trf("rules {ids}", &[("ids", &all.join(", "))])
}

/// What the rules do to a row of a preview.
fn print_ruled(v: &Value) {
    if field(v, "rules").as_array().is_none_or(Vec::is_empty) {
        return;
    }
    let what: Vec<String> =
        [st(field(v, "category")), st(field(v, "payee")), tags(v)].into_iter().filter(|t| !t.is_empty()).collect();
    println!("      → {} ({})", what.join(", "), rule_numbers(v));
}

/// Rules that were skipped.
fn print_broken(v: &Value) {
    for b in field(v, "broken_rules").as_array().into_iter().flatten() {
        let (id, what) = (st(field(b, "id")), st(field(b, "error")));
        println!("! {}", trf("rule {id} was skipped: {what}", &[("id", &id), ("what", &what)]));
    }
}

pub(crate) fn st(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// A column heading.
pub(crate) fn head(s: &str) -> String {
    s.to_uppercase()
}

fn count(v: &Value) -> usize {
    v.as_u64().and_then(|n| usize::try_from(n).ok()).unwrap_or(0)
}

pub(crate) fn cut(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_string() } else { format!("{}…", s.chars().take(n - 1).collect::<String>()) }
}

pub(crate) fn date(v: &Value) -> String {
    parse_date(&st(v)).map(fmt_date).unwrap_or_else(|| st(v))
}

/// The width of a column of ids: those of a shared data file are long.
pub(crate) fn id_width(rows: &[Value], key: &str, least: usize) -> usize {
    rows.iter().map(|r| st(field(r, key)).len()).max().unwrap_or(0).max(least)
}

/// A reconciliation: its balances, the lines of the statement and the transactions that no line is.
fn print_reconciliation(r: &Value) {
    let rec = field(r, "reconciliation");
    let currency = field(rec, "currency");
    println!(
        "{}",
        trf(
            "Reconciliation {id} of {account} on {date}: {status}",
            &[
                ("id", &st(field(rec, "id"))),
                ("account", &st(field(rec, "account"))),
                ("date", &date(field(rec, "statement_date"))),
                ("status", &st(field(rec, "status_text")))
            ]
        )
    );
    if let Some(s) = r.get("stated").filter(|s| s.is_object()) {
        let label = st(field(s, "label"));
        println!(
            "  {}",
            trf(
                "the file states {amount} ({label})",
                &[("amount", &exact(field(s, "balance"), currency)), ("label", &label)]
            )
        );
        if let Some(n) = s.get("notice").filter(|n| n.is_string()) {
            println!("  ! {}", st(n));
        }
    }
    for (label, k) in [
        (tr("Statement balance"), "statement_balance"),
        (tr("Balance of the books"), "books_balance"),
        (tr("Difference"), "difference"),
    ] {
        println!("  {:<32} {:>18}", label, exact(field(rec, k), currency));
    }
    let lines = field(r, "lines").as_array().cloned().unwrap_or_default();
    if !lines.is_empty() {
        println!("{}", tr("Lines of the statement"));
    }
    let id = |t: &Value| st(field(t, "id"));
    for l in &lines {
        let state = if let Some(t) = l.get("matched").filter(|t| t.is_object()) {
            trf("matched with {id}", &[("id", &id(t))])
        } else if let Some(t) = l.get("exact").filter(|t| t.is_object()) {
            trf("its own transaction {id}: to match (--exact)", &[("id", &id(t))])
        } else if let Some(t) = l.get("reconciled_before").filter(|t| !t.is_null()) {
            trf("reconciled before as {id}", &[("id", &st(t))])
        } else if let Some(t) = l.get("proposed").filter(|t| t.is_object()) {
            let others: Vec<String> =
                field(l, "candidates").as_array().into_iter().flatten().map(id).filter(|o| *o != id(t)).collect();
            let mut text = trf("perhaps {id}", &[("id", &id(t))]);
            if !others.is_empty() {
                text = format!("{text} ({})", trf("or {ids}", &[("ids", &others.join(", "))]));
            }
            text
        } else {
            tr("missing in the books").to_string()
        };
        println!(
            "  {:>5}  {}  {:<32} {:>13}  {}",
            st(field(l, "line")),
            date(field(l, "date")),
            cut(&st(field(l, "payee")), 32),
            eur(field(l, "amount")),
            state
        );
    }
    let books = field(r, "books_only").as_array().cloned().unwrap_or_default();
    if !books.is_empty() {
        println!("{}", tr("In the books, on no line"));
    }
    for t in &books {
        let cleared = if field(t, "ticked").as_bool().unwrap_or(false) { tr("ticked") } else { "" };
        println!(
            "  {:>5}  {}  {:<32} {:>13}  {}",
            id(t),
            date(field(t, "date")),
            cut(&st(field(t, "payee")), 32),
            eur(field(t, "amount")),
            cleared
        );
    }
    if let Some(m) = r.get("message").filter(|m| m.is_string()) {
        println!("{}", st(m));
    }
}

fn print_human(tool: &str, r: &Value) {
    if crate::sales::print(tool, r) {
        return;
    }
    let arr = |k: &str| r.get(k).and_then(|x| x.as_array()).cloned().unwrap_or_default();
    match tool {
        "start_reconciliation"
        | "preview_reconciliation"
        | "match_reconciliation"
        | "unmatch_reconciliation"
        | "add_reconciliation_lines"
        | "clear_reconciliation_transactions" => print_reconciliation(r),
        "list_reconciliations" => {
            for x in arr("reconciliations") {
                println!(
                    "{:>5}  {}  {:<24} {:>18} {:>18}  {}",
                    st(field(&x, "id")),
                    date(field(&x, "statement_date")),
                    cut(&st(field(&x, "account")), 24),
                    exact(field(&x, "statement_balance"), field(&x, "currency")),
                    exact(field(&x, "difference"), field(&x, "currency")),
                    st(field(&x, "status_text"))
                );
            }
        }
        "list_accounts" => {
            let w = id_width(&arr("accounts"), "id", 4);
            println!("{:>w$}  {:<28} {:<18} {:>16}", "ID", head(tr("Account")), head(tr("Type")), head(tr("Balance")));
            for a in arr("accounts") {
                let kind = cashcraft_engine::db::AccountKind::from_code(&st(field(&a, "kind")))
                    .map(|k| k.label())
                    .unwrap_or("");
                println!(
                    "{:>w$}  {:<28} {:<18} {:>16}",
                    st(field(&a, "id")),
                    cut(&st(field(&a, "name")), 28),
                    kind,
                    eur(field(&a, "balance"))
                );
            }
            println!("{:>1$}", trf("Net worth: {amount}", &[("amount", &eur(field(r, "net_worth")))]), w + 65);
        }
        "list_valuations" => {
            for a in arr("accounts") {
                println!(
                    "{}  {}  {}",
                    st(field(&a, "account")),
                    trf("worth {amount}", &[("amount", &eur(field(&a, "balance")))]),
                    trf(
                        "put in {invested}, gain {gain}",
                        &[("invested", &eur(field(&a, "invested"))), ("gain", &eur(field(&a, "gain")))]
                    )
                );
                for v in field(&a, "valuations").as_array().cloned().unwrap_or_default() {
                    println!(
                        "  {}  {:>16}  {:>16}",
                        date(field(&v, "date")),
                        eur(field(&v, "balance")),
                        eur(field(&v, "amount"))
                    );
                }
            }
        }
        "get_transaction" => {
            let t = field(r, "transaction");
            println!(
                "{}  {}  {}  {}  {}",
                st(field(t, "id")),
                date(field(t, "date")),
                st(field(t, "payee")),
                st(field(t, "category")),
                eur(field(t, "amount"))
            );
            for (label, k) in [
                (tr("Notes"), "memo"),
                (tr("Payee written by the bank"), "original_payee"),
                (tr("Notes written by the bank"), "original_memo"),
                (tr("Payee typed before the rules"), "typed_payee"),
                (tr("Notes typed before the rules"), "typed_memo"),
            ] {
                let text = st(field(t, k));
                if !text.is_empty() {
                    println!("  {label}: {text}");
                }
            }
            if !field(field(t, "rules"), "memo").is_null() {
                println!("  {}", tr("The notes are the payee that a rule replaced"));
            }
            if !tags(t).is_empty() {
                println!("  {}: {}", tr("Tags"), tags(t));
            }
            for x in arr("rules") {
                let what = st(field(&x, "summary"));
                println!("  {}", trf("rule {id}: {what}", &[("id", &st(field(&x, "id"))), ("what", &what)]));
            }
        }
        "list_tags" => {
            for t in arr("tags") {
                println!("{:>5}  #{}", st(field(&t, "transactions")), st(field(&t, "tag")));
            }
        }
        "test_rule" => {
            println!("{}", st(field(field(r, "rule"), "summary")));
            for t in arr("transactions") {
                println!(
                    "  {:>5}  {}  {:<40} {:>13}",
                    st(field(&t, "id")),
                    date(field(&t, "date")),
                    cut(&st(field(&t, "payee")), 40),
                    eur(field(&t, "amount"))
                );
            }
            let n = count(field(r, "matches"));
            println!("{}", trn(n, "{n} transaction matches", "{n} transactions match"));
        }
        "preview_rules" => {
            for c in arr("changes") {
                println!(
                    "{:>5}  {}  {:<40} {:>13}",
                    st(field(&c, "id")),
                    date(field(&c, "date")),
                    cut(&st(field(&c, "payee")), 40),
                    eur(field(&c, "amount"))
                );
                let mut what = Vec::new();
                for (old, new) in [("category", "new_category"), ("payee", "new_payee")] {
                    let (old, new) = (st(field(&c, old)), st(field(&c, new)));
                    if !new.is_empty() {
                        what.push(format!("{} ➡ {new}", if old.is_empty() { "—" } else { &old }));
                    }
                }
                let new: Vec<String> = field(&c, "new_tags").as_array().into_iter().flatten().map(st).collect();
                what.extend(new.iter().map(|t| format!("#{t}")));
                println!("       {} ({})", what.join(", "), rule_numbers(&c));
            }
            let n = count(field(r, "count"));
            println!("{}", trn(n, "{n} transaction would change", "{n} transactions would change"));
            println!(
                "{}",
                trf("To apply exactly this: rules apply --token {token}", &[("token", &st(field(r, "token")))])
            );
            print_broken(r);
        }
        "apply_rules" => {
            println!("{}", st(field(r, "message")));
            if !field(r, "run").is_null() {
                println!("{}", trf("To undo it: rules undo {run}", &[("run", &st(field(r, "run")))]));
            }
            print_broken(r);
        }
        "list_transactions" | "transfer_candidates" => {
            let w = id_width(&arr("transactions"), "id", 5);
            println!(
                "{:>w$}  {:<10}  {:<16} {:<30} {:<24} {:>13}",
                "ID",
                head(tr("Date")),
                head(tr("Account")),
                head(tr("Payee")),
                head(tr("Category")),
                head(tr("Amount"))
            );
            for t in arr("transactions") {
                println!(
                    "{:>w$}  {:<10}  {:<16} {:<30} {:<24} {:>13}  {}",
                    st(field(&t, "id")),
                    date(field(&t, "date")),
                    cut(&st(field(&t, "account")), 16),
                    cut(&st(field(&t, "payee")), 30),
                    cut(&st(field(&t, "category")), 24),
                    eur(field(&t, "amount")),
                    tags(&t)
                );
            }
            let n = count(field(r, "count"));
            println!("{}", trn(n, "{n} transaction", "{n} transactions"));
        }
        "spending_by_category" => {
            println!(
                "{}",
                trf("From {from} to {to}", &[("from", &date(field(r, "from"))), ("to", &date(field(r, "to")))])
            );
            for c in arr("categories") {
                println!("  {:<36} {:>14}", cut(&st(field(&c, "category")), 36), eur(field(&c, "total")));
            }
            println!("  {:<36} {:>14}", tr("Income"), eur(field(r, "income")));
            println!("  {:<36} {:>14}", tr("Expenses"), eur(field(r, "expense")));
            println!("  {:<36} {:>14}", tr("Saved"), eur(field(r, "net")));
        }
        "monthly_summary" => {
            println!(
                "{:<9} {:>14} {:>14} {:>14}",
                head(tr("Month")),
                head(tr("Income")),
                head(tr("Expenses")),
                head(tr("Saved"))
            );
            for m in arr("months") {
                println!(
                    "{:<9} {:>14} {:>14} {:>14}",
                    st(field(&m, "month")),
                    eur(field(&m, "income")),
                    eur(field(&m, "expense")),
                    eur(field(&m, "net"))
                );
            }
        }
        "net_worth" => {
            for m in arr("history") {
                println!("{:<9} {:>16}", st(field(&m, "month")), eur(field(&m, "net_worth")));
            }
            println!("{}", trf("Current net worth: {amount}", &[("amount", &eur(field(r, "net_worth")))]));
        }
        "account_history" => {
            for m in arr("history") {
                println!("{:<9} {:>16}", st(field(&m, "month")), eur(field(&m, "balance")));
            }
            println!(
                "{}",
                trf(
                    "Current balance of {account}: {amount}",
                    &[("account", &st(field(r, "account"))), ("amount", &eur(field(r, "balance")))]
                )
            );
        }
        "budget_status" => {
            println!("{}", trf("Budget of {month}", &[("month", &st(field(r, "month")))]));
            println!(
                "  {:<30} {:>12} {:>12} {:>12}",
                head(tr("Category")),
                head(tr("Budget")),
                head(tr("Spent")),
                head(tr("Left"))
            );
            for l in arr("lines") {
                println!(
                    "  {:<30} {:>12} {:>12} {:>12}",
                    cut(&st(field(&l, "category")), 30),
                    eur(field(&l, "budget")),
                    eur(field(&l, "spent")),
                    eur(field(&l, "remaining"))
                );
            }
        }
        "list_envelopes" => print_envelopes(r),
        "envelope_settings" => {
            if let Some(m) = r.get("message").filter(|m| !m.is_null()) {
                println!("{}", st(m));
            }
            let mode = if st(field(r, "mode")) == "envelopes" { tr("envelopes") } else { tr("monthly limits") };
            println!("{}", trf("Budget: {mode}", &[("mode", &mode)]));
            println!("{}", trf("The envelopes start in {month}", &[("month", &st(field(r, "start")))]));
        }
        "list_categories" => {
            for c in arr("categories") {
                let kind = if field(&c, "is_income").as_bool().unwrap_or(false) { tr("income") } else { tr("expense") };
                println!("{:>4}  {:<36} {}", st(field(&c, "id")), st(field(&c, "path")), kind);
            }
        }
        "list_rules" | "move_rule" => {
            for x in arr("rules") {
                println!("{:>4}  {}", st(field(&x, "id")), st(field(&x, "summary")));
                let problem = st(field(&x, "problem"));
                if !problem.is_empty() {
                    println!("      ! {problem}");
                }
            }
        }
        "add_rule" | "update_rule" => {
            println!("{:>4}  {}", st(field(r, "id")), st(field(field(r, "rule"), "summary")));
        }
        "forecast" => {
            for f in arr("forecasts") {
                println!("{}", st(field(&f, "account")));
                println!(
                    "  {}  {:<40} {:>12}",
                    date(field(&f, "from")),
                    tr("Balance today"),
                    eur(field(&f, "balance"))
                );
                for x in field(&f, "items").as_array().into_iter().flatten() {
                    let late = if field(x, "overdue").as_u64().unwrap_or(0) > 0 { " *" } else { "" };
                    println!(
                        "  {}  {:<40} {:>12} {:>12}",
                        date(field(x, "date")),
                        cut(&format!("{}{late}", st(field(x, "payee"))), 40),
                        eur(field(x, "amount")),
                        eur(field(x, "balance"))
                    );
                }
            }
            if let Some(m) = r.get("message").filter(|m| !m.is_null()) {
                println!("{}", st(m));
            }
        }
        "list_scheduled" => {
            for x in arr("scheduled") {
                let every =
                    cashcraft_engine::db::unit_label(&st(field(&x, "unit")), field(&x, "every").as_i64().unwrap_or(1));
                let repetition = match field(&x, "until") {
                    Value::Null => every,
                    last => trf("{every}, until {date}", &[("every", &every), ("date", &date(last))]),
                };
                println!(
                    "{:>4}  {}  {:<16} {:<28} {:>12}  {}",
                    st(field(&x, "id")),
                    date(field(&x, "next_date")),
                    cut(&st(field(&x, "account")), 16),
                    cut(&st(field(&x, "payee")), 28),
                    eur(field(&x, "amount")),
                    repetition
                );
            }
        }
        "list_ledger_accounts" => {
            let w = id_width(&arr("accounts"), "ledger_account_id", 4);
            println!("{:>w$}  {:<8} {:<44} {}", "ID", head(tr("Code")), head(tr("Account")), head(tr("Balance")));
            let all = arr("accounts");
            for class in Class::ALL {
                println!("{}", class.label());
                for a in all.iter().filter(|a| st(field(a, "class")) == class.code()) {
                    let balances: Vec<String> = field(a, "balances")
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|b| exact(field(b, "amount"), field(b, "currency")))
                        .collect();
                    println!(
                        "{:>w$}  {:<8} {:<44} {}",
                        st(field(a, "ledger_account_id")),
                        cut(&st(field(a, "code")), 8),
                        cut(&st(field(a, "path")), 44),
                        balances.join(", ")
                    );
                }
            }
        }
        "get_entry" => print_entry(field(r, "entry")),
        "list_entries" => arr("entries").iter().for_each(print_entry),
        "trial_balance" => {
            println!("{:<44} {:>20} {:>20}", head(tr("Account")), head(tr("Debit")), head(tr("Credit")));
            let total = tr("Total").to_string();
            for l in arr("lines").iter().chain(&arr("totals")) {
                let name = l.get("account").map_or_else(|| total.clone(), st);
                let cur = field(l, "currency");
                println!(
                    "{:<44} {:>20} {:>20}",
                    cut(&name, 44),
                    exact(field(l, "debit"), cur),
                    exact(field(l, "credit"), cur)
                );
            }
        }
        "verify_ledger" => {
            println!("{}", st(field(r, "message")));
            for p in arr("problems") {
                println!("  {}", st(&p));
            }
        }
        "list_card_statements" => {
            for s in arr("statements") {
                let paid = match field(&s, "payment_id") {
                    Value::Null => tr("not linked").to_string(),
                    id if field(&s, "matches") == &json!(false) => {
                        trf("transaction {id} pays another amount", &[("id", id)])
                    }
                    id => trf("paid by transaction {id}", &[("id", id)]),
                };
                println!("{}  {paid}", statement_line(&s));
            }
        }
        "list_saved_columns" => {
            for l in arr("saved_columns") {
                println!(
                    "{:>4}  {}  {}",
                    st(field(&l, "id")),
                    st(field(&l, "account")),
                    cut(&st(field(&l, "layout")), 70)
                );
                if field(&l, "readable") == &json!(false) {
                    println!("      {}", tr("it cannot be read: forget it"));
                    continue;
                }
                let columns = field(&l, "columns").as_object().into_iter().flatten();
                let columns: Vec<String> = columns.map(|(k, c)| format!("{k}={}", st(c))).collect();
                let sign = if field(&l, "invert") == &json!(true) { tr("inverted") } else { tr("as in the file") };
                let text = trf(
                    "{columns}; sign {sign}, dates {dates}, decimals {decimals}",
                    &[
                        ("columns", &columns.join(", ")),
                        ("sign", &sign),
                        ("dates", &st(field(&l, "date_format"))),
                        ("decimals", &st(field(&l, "decimal_separator"))),
                    ],
                );
                println!("      {text}");
            }
        }
        "propose_card_payments" => print_payments(&arr("card_payments")),
        "preview_csv" | "import_csv" => {
            let f = field(r, "format");
            let statement = field(r, "statement");
            if !statement.is_null() {
                print_statement(statement);
            }
            let ofx = field(r, "ofx");
            print_ofx(ofx, field(r, "ledger_balance"));
            if statement.is_null() && ofx.is_null() {
                println!(
                    "{}",
                    trf(
                        "Format: separator '{separator}', encoding {encoding}, decimals '{decimal}', header on row {row}",
                        &[
                            ("separator", &st(field(f, "delimiter"))),
                            ("encoding", &st(field(f, "encoding"))),
                            ("decimal", &st(field(f, "decimal_separator"))),
                            ("row", &st(field(f, "header_row")))
                        ]
                    )
                );
            }
            let m = field(f, "mapping");
            for (k, label) in [
                ("date", tr("Date")),
                ("amount", tr("Amount")),
                ("credit", tr("Income")),
                ("debit", tr("Expenses")),
                ("payee", tr("Payee")),
                ("description", tr("Description")),
                ("extra", tr("Details")),
            ] {
                if !m[k].is_null() {
                    println!("  {:<13} ← \"{}\"", label, st(&m[k]));
                }
            }
            if !field(f, "saved_columns").is_null() {
                println!("{}", tr("Columns remembered from the last import of this layout"));
            }
            for p in arr("problems") {
                let (line, error) = (st(field(&p, "line")), st(field(&p, "error")));
                println!("  ! {}", trf("line {line}: {error}", &[("line", &line), ("error", &error)]));
            }
            // Those of an import were told before it.
            for n in arr("notices").iter().filter(|_| r.get("message").is_none()) {
                println!("! {}", st(n));
            }
            print_likely(&arr("likely_duplicates"));
            print_deletions(field(r, "deletions"));
            print_deletions(field(field(r, "result"), "deletions"));
            if let Some(msg) = r.get("message") {
                println!("{}", st(msg));
                print_payments(&arr("card_payments"));
                print_transfers(field(r, "result"));
                print_broken(field(r, "result"));
            } else {
                println!(
                    "{}",
                    trf(
                        "Transactions found: {found} (rows skipped: {skipped}), from {from} to {to}, sum {sum}",
                        &[
                            ("found", &st(field(r, "rows_found"))),
                            ("skipped", &st(field(r, "rows_skipped"))),
                            ("from", &date(field(r, "first_date"))),
                            ("to", &date(field(r, "last_date"))),
                            ("sum", &eur(field(r, "sum")))
                        ]
                    )
                );
                if !field(r, "refused").is_null() {
                    let error = st(field(r, "refused"));
                    println!("! {}", trf("The import would be refused: {error}", &[("error", &error)]));
                }
                for (i, p) in arr("preview").into_iter().enumerate() {
                    println!(
                        "{:>4}  {}  {:<40} {:>12}",
                        i + 1,
                        date(field(&p, "date")),
                        cut(&st(field(&p, "payee")), 40),
                        eur(field(&p, "amount"))
                    );
                    print_ruled(field(&p, "ruled"));
                }
                print_broken(r);
            }
        }
        _ => {
            if let Some(msg) = r.get("message") {
                println!("{}", st(msg));
            } else {
                println!("{}", serde_json::to_string_pretty(r).unwrap_or_default());
            }
        }
    }
}

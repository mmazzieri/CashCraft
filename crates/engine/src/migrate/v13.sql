-- The tables of format 13. Never change this text.
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS accounts (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE COLLATE NOCASE,
    kind TEXT NOT NULL,
    currency TEXT NOT NULL DEFAULT 'EUR',
    iban TEXT NOT NULL DEFAULT '',
    archived INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS categories (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    parent_id INTEGER REFERENCES categories(id) ON DELETE CASCADE,
    is_income INTEGER NOT NULL DEFAULT 0,
    UNIQUE(name, parent_id)
);
CREATE TABLE IF NOT EXISTS category_budgets (
    category_id INTEGER PRIMARY KEY REFERENCES categories(id) ON DELETE CASCADE,
    monthly INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS scheduled_items (
    id INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    to_account_id INTEGER REFERENCES accounts(id) ON DELETE CASCADE,
    amount INTEGER NOT NULL,
    payee TEXT NOT NULL DEFAULT '',
    memo TEXT NOT NULL DEFAULT '',
    category_id INTEGER REFERENCES categories(id) ON DELETE SET NULL,
    next_date TEXT NOT NULL,
    every INTEGER NOT NULL DEFAULT 1,
    unit TEXT NOT NULL DEFAULT 'month',
    last_date TEXT,
    end_by_times INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE ledger_accounts (
    id INTEGER PRIMARY KEY,
    class TEXT NOT NULL CHECK (class IN ('asset','liability','equity','income','expense')),
    parent_id INTEGER REFERENCES ledger_accounts(id) ON DELETE SET NULL,
    name TEXT NOT NULL DEFAULT '',
    code TEXT NOT NULL DEFAULT '',
    currency TEXT,
    money_account_id INTEGER UNIQUE REFERENCES accounts(id),
    category_id INTEGER UNIQUE REFERENCES categories(id),
    system TEXT UNIQUE
);
CREATE INDEX ledger_parent ON ledger_accounts(parent_id);
CREATE UNIQUE INDEX ledger_code ON ledger_accounts(code) WHERE code <> '';
CREATE TABLE entries (
    id INTEGER PRIMARY KEY,
    date TEXT NOT NULL,
    payee TEXT NOT NULL DEFAULT '',
    memo TEXT NOT NULL DEFAULT '',
    opening_account_id INTEGER UNIQUE REFERENCES accounts(id)
);
CREATE INDEX entry_date ON entries(date);
CREATE TABLE journal_postings (
    id INTEGER PRIMARY KEY,
    entry_id INTEGER NOT NULL REFERENCES entries(id) ON DELETE CASCADE,
    ledger_account_id INTEGER NOT NULL REFERENCES ledger_accounts(id),
    amount INTEGER NOT NULL CHECK (typeof(amount) = 'integer'),
    currency TEXT NOT NULL,
    cleared INTEGER NOT NULL DEFAULT 0,
    import_hash TEXT,
    payee TEXT,
    memo TEXT,
    date TEXT,
    origin TEXT,
    other_hashes TEXT,
    original_payee TEXT,
    original_memo TEXT,
    tags TEXT,
    rules TEXT
);
CREATE INDEX posting_entry ON journal_postings(entry_id);
CREATE INDEX posting_account ON journal_postings(ledger_account_id);
CREATE UNIQUE INDEX posting_import_hash ON journal_postings(ledger_account_id, import_hash) WHERE import_hash IS NOT NULL;
CREATE TABLE ledger_turnover (id INTEGER PRIMARY KEY CHECK (id = 1), total INTEGER NOT NULL);
INSERT INTO ledger_turnover VALUES (1, 0);
CREATE TRIGGER posting_added AFTER INSERT ON journal_postings BEGIN
    UPDATE ledger_turnover SET total = total + abs(NEW.amount);
END;
CREATE TRIGGER posting_changed AFTER UPDATE OF amount ON journal_postings BEGIN
    UPDATE ledger_turnover SET total = total - abs(OLD.amount) + abs(NEW.amount);
END;
CREATE TRIGGER posting_removed AFTER DELETE ON journal_postings BEGIN
    UPDATE ledger_turnover SET total = total - abs(OLD.amount);
END;
CREATE TRIGGER account_gets_ledger AFTER INSERT ON accounts BEGIN
    INSERT INTO ledger_accounts(class, currency, money_account_id)
    VALUES (CASE WHEN NEW.kind IN ('credit_card','loan') THEN 'liability' ELSE 'asset' END,
            CASE WHEN trim(NEW.currency) = '' THEN 'EUR' ELSE upper(trim(NEW.currency)) END, NEW.id);
END;
CREATE TRIGGER account_kind_sets_class AFTER UPDATE OF kind ON accounts BEGIN
    UPDATE ledger_accounts
    SET class = CASE WHEN NEW.kind IN ('credit_card','loan') THEN 'liability' ELSE 'asset' END
    WHERE money_account_id = NEW.id;
END;
CREATE TRIGGER category_gets_ledger AFTER INSERT ON categories BEGIN
    INSERT INTO ledger_accounts(class, parent_id, category_id)
    VALUES (CASE WHEN NEW.is_income THEN 'income' ELSE 'expense' END,
            (SELECT id FROM ledger_accounts WHERE category_id = NEW.parent_id), NEW.id);
END;
INSERT INTO ledger_accounts(class, system) VALUES ('equity', 'opening_balances'), ('expense', 'uncategorized');
CREATE TABLE card_statements (
    id INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    closing_date TEXT NOT NULL,
    debit_date TEXT NOT NULL,
    amount INTEGER NOT NULL,
    import_key TEXT NOT NULL,
    payment_id INTEGER REFERENCES journal_postings(id) ON DELETE SET NULL,
    UNIQUE (account_id, import_key)
);
CREATE INDEX card_statement_payment ON card_statements(payment_id);
CREATE TABLE IF NOT EXISTS csv_layouts (
    id INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    signature TEXT NOT NULL,
    headers TEXT NOT NULL,
    settings TEXT NOT NULL,
    UNIQUE (account_id, signature)
);
CREATE TABLE IF NOT EXISTS transaction_rules (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    position INTEGER NOT NULL,
    pattern TEXT NOT NULL DEFAULT '',
    payee TEXT NOT NULL DEFAULT '',
    memo TEXT NOT NULL DEFAULT '',
    is_regex INTEGER NOT NULL DEFAULT 0,
    amount_min INTEGER,
    amount_max INTEGER,
    sign TEXT NOT NULL DEFAULT 'any',
    account_id INTEGER REFERENCES accounts(id) ON DELETE CASCADE,
    category_id INTEGER REFERENCES categories(id) ON DELETE CASCADE,
    tags TEXT NOT NULL DEFAULT '',
    rename_payee TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS rule_runs (id INTEGER PRIMARY KEY AUTOINCREMENT, made_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS rule_changes (
    run_id INTEGER NOT NULL REFERENCES rule_runs(id) ON DELETE CASCADE,
    posting_id INTEGER NOT NULL,
    before_state TEXT NOT NULL,
    after_state TEXT NOT NULL,
    was_categorized INTEGER NOT NULL,
    before_category INTEGER REFERENCES categories(id) ON DELETE SET NULL,
    PRIMARY KEY (run_id, posting_id)
);
CREATE TABLE IF NOT EXISTS reconciliations (
    id INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    statement_date TEXT NOT NULL,
    statement_balance INTEGER NOT NULL,
    source TEXT NOT NULL DEFAULT 'typed',
    state TEXT NOT NULL DEFAULT 'open' CHECK (state IN ('open','finished','undone')),
    started_at TEXT NOT NULL,
    finished_at TEXT,
    opening_balance INTEGER,
    currency TEXT
);
CREATE UNIQUE INDEX IF NOT EXISTS reconciliation_open ON reconciliations(account_id) WHERE state = 'open';
CREATE TABLE IF NOT EXISTS reconciliation_lines (
    id INTEGER PRIMARY KEY,
    reconciliation_id INTEGER NOT NULL REFERENCES reconciliations(id) ON DELETE CASCADE,
    line INTEGER NOT NULL,
    date TEXT NOT NULL,
    amount INTEGER NOT NULL,
    payee TEXT NOT NULL DEFAULT '',
    memo TEXT NOT NULL DEFAULT '',
    hash TEXT NOT NULL,
    marks TEXT NOT NULL DEFAULT '',
    card_row INTEGER NOT NULL DEFAULT 0,
    known_id INTEGER,
    posting_id INTEGER REFERENCES journal_postings(id) ON DELETE SET NULL,
    added_here INTEGER NOT NULL DEFAULT 0,
    UNIQUE (reconciliation_id, line)
);
CREATE INDEX IF NOT EXISTS reconciliation_line_posting ON reconciliation_lines(posting_id);
CREATE TABLE IF NOT EXISTS reconciled_postings (
    id INTEGER PRIMARY KEY,
    reconciliation_id INTEGER NOT NULL REFERENCES reconciliations(id) ON DELETE CASCADE,
    posting_id INTEGER NOT NULL,
    date TEXT NOT NULL,
    amount INTEGER NOT NULL,
    ledger_account_id INTEGER NOT NULL,
    released INTEGER NOT NULL DEFAULT 0,
    line_id INTEGER,
    was_cleared INTEGER NOT NULL DEFAULT 0,
    was_added INTEGER NOT NULL DEFAULT 0,
    added_keys TEXT,
    UNIQUE (reconciliation_id, posting_id)
);
CREATE INDEX IF NOT EXISTS reconciled_posting ON reconciled_postings(posting_id);
CREATE TABLE IF NOT EXISTS posting_ids (id INTEGER PRIMARY KEY CHECK (id = 1), last INTEGER NOT NULL DEFAULT 0);
INSERT OR IGNORE INTO posting_ids(id, last) VALUES (1, 0);
UPDATE posting_ids SET last = MAX(last, (SELECT COALESCE(MAX(id), 0) FROM journal_postings));
CREATE TRIGGER IF NOT EXISTS posting_id_used AFTER INSERT ON journal_postings BEGIN
    UPDATE posting_ids SET last = NEW.id WHERE NEW.id > last;
END;
CREATE TABLE IF NOT EXISTS envelopes (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    overspending TEXT NOT NULL DEFAULT 'carry' CHECK (overspending IN ('carry','next_month'))
);
CREATE TABLE IF NOT EXISTS envelope_changes (
    id INTEGER PRIMARY KEY,
    group_id INTEGER NOT NULL,
    month TEXT NOT NULL CHECK (length(month) = 7),
    kind TEXT NOT NULL CHECK (kind IN ('assign','move','link','delete','undo')),
    from_envelope_id INTEGER REFERENCES envelopes(id),
    to_envelope_id INTEGER REFERENCES envelopes(id),
    category_id INTEGER REFERENCES categories(id) ON DELETE SET NULL,
    amount INTEGER NOT NULL DEFAULT 0 CHECK (typeof(amount) = 'integer'),
    made_at TEXT NOT NULL,
    reason TEXT NOT NULL DEFAULT '',
    undoes INTEGER
);
CREATE INDEX IF NOT EXISTS envelope_change_month ON envelope_changes(month);
CREATE INDEX IF NOT EXISTS envelope_change_group ON envelope_changes(group_id);
CREATE INDEX IF NOT EXISTS envelope_change_undoes ON envelope_changes(undoes);
CREATE INDEX IF NOT EXISTS envelope_change_to ON envelope_changes(to_envelope_id, month);
CREATE INDEX IF NOT EXISTS envelope_change_from ON envelope_changes(from_envelope_id, month);
CREATE INDEX IF NOT EXISTS envelope_change_category ON envelope_changes(category_id);
CREATE TABLE IF NOT EXISTS valuations (
    entry_id INTEGER PRIMARY KEY REFERENCES entries(id) ON DELETE CASCADE,
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    value INTEGER NOT NULL CHECK (typeof(value) = 'integer')
);
CREATE INDEX IF NOT EXISTS valuation_account ON valuations(account_id);
INSERT INTO ledger_accounts(class, name, system)
SELECT 'equity', 'Changes in value', 'market_value'
WHERE NOT EXISTS (SELECT 1 FROM ledger_accounts WHERE system = 'market_value');

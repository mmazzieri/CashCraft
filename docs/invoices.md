# Quotes and invoices

For freelancers and small studios: the customers, the items and services they buy, quotes, invoices and credit notes,
in the same data file as the rest of the books. *Quotes and invoices* in the sidebar, `cashcraft-cli invoices` (or
`fatture`), and the operations of the MCP server below. Since format 14.

## Customers and items

A customer has a name, unique whatever the case, and optionally an address, a VAT number, a tax code, an email and
notes. A customer with quotes or invoices cannot be deleted.

An item (an hour of work, a product, a fee) has a name, a unit, a price before tax, a tax rate and the category of
the income. Choosing it fills a line of a document; the line keeps what it says when the item changes or goes.

## Documents

A quote, an invoice or a credit note has a customer, a date, an optional due date, notes, an optional series and lines.
A line has a description, a quantity (up to three decimals), a unit, a price of one unit before tax, a discount in
percent, a tax rate in percent (up to two decimals each) and the category of its income.

**Amounts are exact.** The amount of a line is quantity × price × (100% − discount), rounded to the cent, halves away
from zero. The tax of each rate is worked out on the sum of the lines at that rate, once, and rounded the same way;
the total is what the lines come to plus the taxes. Quantities are kept in thousandths and rates in hundredths of a
percent, as whole numbers, so nothing goes through floating point.

### Quotes

A quote is numbered when it is written, in its series and in the year of its date (`1/2026`, `1/A/2026` with series
`A`). It is a draft, sent, accepted or declined, as the user marks it.

**Make the invoice** (`invoice_quote`, `cashcraft-cli invoices convert <quote> [--issue]`) writes an invoice with the
customer, notes and lines of the quote, dated today or on the day given, as a draft or issued at once. The quote
becomes accepted and keeps the link both ways; from then on it is kept as it was accepted, and it cannot be invoiced
twice. A declined quote is not invoiced until it is marked accepted again.

### Invoices and their numbers

An invoice is a draft until it is issued. A draft has no number: it can be changed or deleted freely. **Issue**
(`issue_document`) gives it the next number of its series in the year of its date and posts its entry. So numbers
have no gaps, whatever drafts are deleted, and they follow the dates: an invoice cannot be issued with a date before
that of the last one issued in its series and year.

An issued invoice is never changed or deleted. Triggers of the data file refuse it to any program that writes there,
and its entry cannot be deleted from the ledger. A mistake is corrected with a credit note.

Each line needs a category before the invoice is issued: it is where the income goes in the reports.

### Credit notes

**Credit note…** on an issued invoice (`credit_note`) writes a draft credit note for the same customer with the lines
of the invoice; changing them credits part of it. Credit notes have numbers of their own, in the same way as
invoices, and together they cannot take back more than the total of their invoice.

### Copies

**Duplicate** (`duplicate_document`, `cashcraft-cli invoices duplicate <id> [--date]`) copies a quote or an invoice,
issued or not, with its customer, series, notes and lines, dated today or on the day given: a quote becomes a new quote,
numbered at once and a draft; an invoice becomes a draft invoice, with no number until it is issued. The copy is linked
to nothing, and a due date keeps its distance from the date. A credit note is not copied: it belongs to its invoice. In
the window, a document that can still change is saved before it is copied.

### Invoices sent through an invoicing service

Invoices written and sent elsewhere are brought in from their electronic invoice files (FatturaPA 1.2, the XML that
an invoicing service exports): **Import electronic invoices…** in the Invoices tab, `import_einvoices`, or
`cashcraft-cli invoices import <file> --category <income category> [--fund-category <category>] [--dry-run]`. The file
is one invoice in XML or a ZIP of them, as the service exports a selection; signed files (`.p7m`) are refused, since
their XML is wrapped in the signature.

Each invoice is issued in the books with the number, series, date, customer and lines it has: `FPR 3/26` is number 3 of
series `FPR` in 2026, shown as *3/FPR/2026*. A customer is found by VAT number, then tax code, then name, and added
when there is none. The pension fund contribution (`DatiCassaPrevidenziale`, such as the 4% of the engineers' and
architects' fund) becomes a line of its own, in the fees' category or in the one chosen for it. Due dates come from the
payment terms.

The import is all or nothing, and shown before it is written. An invoice already in the books with the same number and
total is left as it is, so the same file can be imported again; with another total it is an error. The numbers of a
series must follow on from the last one in the books, so the invoices are imported in order and none is skipped.
Credit notes (TD04), invoices with a withholding tax, other document types and currencies other than the euro are
refused with their reason: they are not imported yet.

## In the books

Issuing an invoice posts one entry on its date, with the customer as payee and *Invoice 1/2026* as notes:

| Account | Debit | Credit |
|---|---|---|
| *Receivables* (`system = receivables`, asset) | the total | |
| each category of the lines | | its amount before tax |
| *VAT payable* (`system = vat_payable`, liability) | | the tax |

A credit note posts the same with the sides swapped. The two accounts of the chart are added with the first invoice
issued. So the income counts in the reports and budgets on the date of the invoice, the tax does not, and the net worth
counts what customers owe. Payments and overdue invoices come next (issue #8).

Deleting a category moves the postings of its lines to *Uncategorized*, as for any posting; the line loses its
category and keeps everything else.

## Limits

At most 998 lines a document; a quantity of at most a million units either way; prices and totals within the amounts
of the ledger; names of at most 200 characters and other texts of at most 4000. Amounts are in euros.

## Operations (MCP and `cashcraft-cli call`)

`list_customers`, `save_customer`, `delete_customer`, `list_items`, `save_item`, `delete_item`, `list_documents`,
`get_document`, `create_document`, `update_document`, `delete_document`, `set_quote_status`, `invoice_quote`, `duplicate_document`,
`issue_document`, `credit_note`, `import_einvoices` (`path`, `category`, `fund_category`, `dry_run`). Amounts come out in euros; quantities and rates as exact decimal text (`"2.5"`, `"22"`).

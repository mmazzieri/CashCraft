# Quotes and invoices

**Quotes and invoices** keeps customers, items and services, quotes and invoices in the same data file as the books.

- A quote has lines, discounts and taxes; it becomes an invoice in one step.
- An invoice takes the next number of its series only when it is **issued**, so there are no gaps. Issuing records what the customer owes, the income and the VAT.
- An issued invoice is corrected with a **credit note**, not changed.
- A quote or an invoice can be duplicated.
- Invoices sent through an invoicing service are imported from their electronic invoice files (XML, or a ZIP of them).

use super::*;
use crate::gui::View;
use cashcraft_engine::i18n::{Lang, with_lang};

/// Draws the screen as it is, twice, as a window would.
fn draw(app: &mut App) {
    let ctx = egui::Context::default();
    for _ in 0..2 {
        ctx.run_ui(Default::default(), |ui| app.sales_view(ui)).textures_delta.clear();
    }
}

/// Runs a button of the form, as a click would.
fn press(app: &mut App, a: Action) {
    let ctx = egui::Context::default();
    let mut a = Some(a);
    ctx.run_ui(Default::default(), |ui| {
        if let Some(a) = a.take() {
            app.form_action(ui, a);
        }
    })
    .textures_delta
    .clear();
}

fn app_with_customer() -> App {
    let db = Db::open_in_memory().unwrap();
    db.save_customer(&Customer { name: "Studio Rossi".into(), ..Default::default() }).unwrap();
    let mut app = App::new(db, None);
    app.view = View::Sales;
    app
}

/// What a form shows reads back as the document, in both languages.
#[test]
fn the_form_reads_back_what_it_shows() {
    for l in [Lang::It, Lang::En] {
        with_lang(l, || {
            let app = app_with_customer();
            let mut f = app.new_form(DocKind::Invoice, app.db.customers().unwrap().first().map(|c| c.id));
            f.lines[0] = LineForm {
                description: "Analysis".into(),
                quantity: fmt_decimal(2500, QUANTITY_PLACES),
                price: fmt_plain(123_456),
                discount: fmt_decimal(1050, RATE_PLACES),
                tax: "22".into(),
                ..f.lines[0].clone()
            };
            let id = f.save(&app.db).unwrap();
            let d = app.db.document(id).unwrap();
            let again = DocForm::of(&d);
            assert_eq!(again.read().unwrap(), f.read().unwrap());
            assert_eq!(again.read().unwrap().lines[0].quantity, 2500);
            assert!(d.lines[0].line.category_id.is_some(), "a new line takes an income category");
        });
    }
}

/// From the quote to the issued invoice with the buttons of the form; each screen is drawn on the way.
#[test]
fn a_quote_becomes_an_issued_invoice_with_the_buttons() {
    let mut app = app_with_customer();
    draw(&mut app);
    for tab in Tab::ALL {
        app.sales.tab = tab;
        draw(&mut app);
    }
    let customer = app.db.customers().unwrap().first().map(|c| c.id);
    let mut f = app.new_form(DocKind::Quote, customer);
    f.lines[0].description = "Design".into();
    f.lines[0].price = "100".into();
    f.lines[0].tax = "22".into();
    app.sales.form = Some(f);
    draw(&mut app);
    assert_eq!(app.sales.form.as_ref().unwrap().totals.total, 12_200, "the totals follow what is typed");
    press(&mut app, Action::Save);
    let quote = app.sales.form.as_ref().and_then(|f| f.id).unwrap();
    press(&mut app, Action::Invoice);
    let invoice = app.sales.form.clone().unwrap();
    assert_eq!((invoice.kind, invoice.quote_id, invoice.status), (DocKind::Invoice, Some(quote), Status::Draft));
    draw(&mut app);
    // A wrong date stays in the form, with nothing issued.
    app.sales.form.as_mut().unwrap().date = "32/13/2026".into();
    press(&mut app, Action::Issue);
    let f = app.sales.form.clone().unwrap();
    assert!(!f.error.is_empty() && f.status == Status::Draft);
    app.sales.form.as_mut().unwrap().date = fmt_date(db::today());
    press(&mut app, Action::Issue);
    let issued = app.sales.form.clone().unwrap();
    assert_eq!((issued.status, issued.label.is_empty()), (Status::Issued, false));
    assert!(issued.read_only());
    draw(&mut app);
    press(&mut app, Action::Credit);
    let credit = app.sales.form.clone().unwrap();
    assert_eq!((credit.kind, credit.invoice_id), (DocKind::CreditNote, issued.id));
    draw(&mut app);
    press(&mut app, Action::Delete);
    assert!(app.sales.form.is_none());
    assert_eq!(app.db.documents(&DocFilter::default()).unwrap().len(), 2);
    assert!(app.db.verify_ledger().unwrap().problems.is_empty());
}

/// A file whose tables cannot be read says so, instead of showing no documents.
#[test]
fn a_failed_read_is_said() {
    let mut app = app_with_customer();
    app.db.conn.execute_batch("ALTER TABLE sale_documents RENAME TO gone").unwrap();
    draw(&mut app);
    assert!(matches!(app.sales.read, Some(Err(_))));
}

#[test]
fn customers_and_items_are_saved_from_their_forms() {
    let mut app = app_with_customer();
    let item = ItemForm { name: "Hour".into(), price: "60".into(), tax: "22".into(), ..Default::default() };
    let saved = item.read().unwrap();
    assert_eq!((saved.unit_price, saved.tax_rate), (6_000, 2_200));
    assert!(ItemForm { tax: "x".into(), ..item.clone() }.read().is_err());
    app.db.save_sale_item(&saved).unwrap();
    app.sales.tab = Tab::Items;
    app.sales.item = Some(ItemForm::of(&app.db.find_sale_item("Hour").unwrap()));
    draw(&mut app);
    app.sales.tab = Tab::Customers;
    app.sales.customer = Some(CustomerForm::default());
    draw(&mut app);
}

/// An editor of customers or items holds what other computers write only while it is on screen.
#[test]
fn a_hidden_editor_lets_the_shared_file_go() {
    let mut app = app_with_customer();
    app.sales.tab = Tab::Customers;
    app.sales.customer = Some(CustomerForm::default());
    draw(&mut app);
    assert!(app.sales.editing());
    app.sales.tab = Tab::Quotes;
    draw(&mut app);
    assert!(!app.sales.editing());
    app.sales.tab = Tab::Items;
    app.sales.item = Some(ItemForm::default());
    app.go(View::Reports);
    assert!(!app.sales.editing());
}

/// Duplicate saves what is typed in a document that can change, then opens the copy; an issued invoice is copied
/// as it is, into a draft.
#[test]
fn duplicate_opens_a_copy_of_what_is_on_screen() {
    let mut app = app_with_customer();
    let customer = app.db.customers().unwrap().first().map(|c| c.id);
    let mut f = app.new_form(DocKind::Invoice, customer);
    f.lines[0].description = "Design".into();
    f.lines[0].price = "100".into();
    f.lines[0].tax = "22".into();
    app.sales.form = Some(f);
    press(&mut app, Action::Save);
    let first = app.sales.form.as_ref().and_then(|f| f.id).unwrap();
    app.sales.form.as_mut().unwrap().lines[0].price = "200".into();
    press(&mut app, Action::Duplicate);
    let copy = app.sales.form.clone().unwrap();
    assert_ne!(copy.id, Some(first));
    assert_eq!((copy.kind, copy.status, copy.totals.total), (DocKind::Invoice, Status::Draft, 24_400));
    assert_eq!(app.db.document(first).unwrap().totals.total, 24_400, "the change was saved before copying");
    draw(&mut app);
    press(&mut app, Action::Issue);
    let issued = app.sales.form.clone().unwrap();
    assert!(issued.read_only());
    press(&mut app, Action::Duplicate);
    let again = app.sales.form.clone().unwrap();
    assert_eq!((again.status, again.label.is_empty(), again.totals.total), (Status::Draft, true, 24_400));
    draw(&mut app);
}

/// A fee note of a made-up customer, as an invoicing service writes it.
fn fee_note() -> String {
    "<?xml version=\"1.0\" encoding=\"utf-8\"?>
<p:FatturaElettronica versione=\"FPR12\" xmlns:p=\"http://ivaservizi.agenziaentrate.gov.it/docs/xsd/fatture/v1.2\">
<FatturaElettronicaHeader xmlns=\"\"><CessionarioCommittente><DatiAnagrafici><CodiceFiscale>AAAAAA00A00A000A</CodiceFiscale>
<Anagrafica><Denominazione>Cliente Esempio</Denominazione></Anagrafica></DatiAnagrafici></CessionarioCommittente></FatturaElettronicaHeader>
<FatturaElettronicaBody xmlns=\"\"><DatiGenerali><DatiGeneraliDocumento><TipoDocumento>TD06</TipoDocumento><Divisa>EUR</Divisa>
<Data>2026-03-02</Data><Numero>FPR 1/26</Numero><DatiCassaPrevidenziale><TipoCassa>TC04</TipoCassa><AlCassa>4.00</AlCassa>
<ImportoContributoCassa>4.00</ImportoContributoCassa><AliquotaIVA>0.00</AliquotaIVA><Natura>N2.2</Natura></DatiCassaPrevidenziale><ImportoTotaleDocumento>104.00</ImportoTotaleDocumento>
</DatiGeneraliDocumento></DatiGenerali><DatiBeniServizi><DettaglioLinee><NumeroLinea>1</NumeroLinea><Descrizione>Consulenza</Descrizione>
<PrezzoUnitario>100.00</PrezzoUnitario><PrezzoTotale>100.00</PrezzoTotale><AliquotaIVA>0.00</AliquotaIVA><Natura>N2.2</Natura></DettaglioLinee></DatiBeniServizi>
</FatturaElettronicaBody></p:FatturaElettronica>"
        .to_string()
}

/// A file of electronic invoices is shown as it would be imported, and written only with the button; a second
/// time it is in the books already and the button has nothing to do.
#[test]
fn electronic_invoices_are_previewed_then_imported() {
    let mut app = app_with_customer();
    let fees = app.db.category_by_path("Fees", true, true).unwrap();
    app.reload();
    let path = std::env::temp_dir().join(format!("cashcraft-einvoice-{}.xml", std::process::id()));
    std::fs::write(&path, fee_note()).unwrap();
    app.sales.tab = Tab::Invoices;
    app.sales.import = Some(ImportForm::open(path.clone(), Some(fees)));
    draw(&mut app);
    let preview = app.sales.import.as_ref().and_then(|f| f.preview.clone()).unwrap().unwrap();
    assert_eq!(preview.iter().map(|r| r.outcome).collect::<Vec<_>>(), ["new"]);
    assert!(app.db.documents(&DocFilter::default()).unwrap().is_empty());
    app.sales.import.clone().unwrap().run(&app.db, false).unwrap();
    assert_eq!(app.db.documents(&DocFilter::default()).unwrap().len(), 1);
    app.sales.import = Some(ImportForm::open(path.clone(), Some(fees)));
    draw(&mut app);
    let again = app.sales.import.as_ref().and_then(|f| f.preview.clone()).unwrap().unwrap();
    assert!(again.iter().all(|r| r.outcome == "present"));
    app.sales.tab = Tab::Quotes;
    draw(&mut app);
    assert!(app.sales.import.is_none());
    let _ = std::fs::remove_file(path);
}

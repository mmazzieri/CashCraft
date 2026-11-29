use super::*;
use crate::ledger::tests::assert_sound;

/// A fee note as an invoicing service exports it, with made-up parties: a fee, the stamp duty recharged, and the
/// contribution of 4% to the engineers' pension fund on both.
fn fee_note(number: &str, date: &str, fee: &str, stamp: &str, contribution: &str, total: &str) -> Vec<u8> {
    format!(
        "\u{feff}<?xml version=\"1.0\" encoding=\"utf-8\"?>
<p:FatturaElettronica versione=\"FPR12\" xmlns:p=\"http://ivaservizi.agenziaentrate.gov.it/docs/xsd/fatture/v1.2\">
  <FatturaElettronicaHeader xmlns=\"\">
    <DatiTrasmissione><FormatoTrasmissione>FPR12</FormatoTrasmissione><CodiceDestinatario>XXXXXXX</CodiceDestinatario></DatiTrasmissione>
    <CedentePrestatore><DatiAnagrafici><Anagrafica><Nome>Mario</Nome><Cognome>Rossi</Cognome></Anagrafica><RegimeFiscale>RF19</RegimeFiscale></DatiAnagrafici></CedentePrestatore>
    <CessionarioCommittente>
      <DatiAnagrafici>
        <IdFiscaleIVA><IdPaese>IT</IdPaese><IdCodice>00000000001</IdCodice></IdFiscaleIVA>
        <Anagrafica><Denominazione>Cliente Esempio S.r.l.</Denominazione></Anagrafica>
      </DatiAnagrafici>
      <Sede><Indirizzo>Via Cliente</Indirizzo><NumeroCivico>2</NumeroCivico><CAP>00100</CAP><Comune>Roma</Comune><Provincia>RM</Provincia><Nazione>IT</Nazione></Sede>
    </CessionarioCommittente>
  </FatturaElettronicaHeader>
  <FatturaElettronicaBody xmlns=\"\">
    <DatiGenerali><DatiGeneraliDocumento>
      <TipoDocumento>TD06</TipoDocumento><Divisa>EUR</Divisa><Data>{date}</Data><Numero>{number}</Numero>
      <DatiBollo><BolloVirtuale>SI</BolloVirtuale></DatiBollo>
      <DatiCassaPrevidenziale><TipoCassa>TC04</TipoCassa><AlCassa>4.00</AlCassa><ImportoContributoCassa>{contribution}</ImportoContributoCassa>
        <ImponibileCassa>0</ImponibileCassa><AliquotaIVA>0.00</AliquotaIVA><Natura>N2.2</Natura></DatiCassaPrevidenziale>
      <ImportoTotaleDocumento>{total}</ImportoTotaleDocumento>
    </DatiGeneraliDocumento></DatiGenerali>
    <DatiBeniServizi>
      <DettaglioLinee><NumeroLinea>1</NumeroLinea><Descrizione>Consulenza tecnica</Descrizione><Quantita>1.00</Quantita><PrezzoUnitario>{fee}</PrezzoUnitario><PrezzoTotale>{fee}</PrezzoTotale><AliquotaIVA>0.00</AliquotaIVA><Natura>N2.2</Natura></DettaglioLinee>
      <DettaglioLinee><NumeroLinea>2</NumeroLinea><Descrizione>Imposta di bollo</Descrizione><Quantita>1.00</Quantita><PrezzoUnitario>{stamp}</PrezzoUnitario><PrezzoTotale>{stamp}</PrezzoTotale><AliquotaIVA>0.00</AliquotaIVA><Natura>N2.2</Natura></DettaglioLinee>
      <DatiRiepilogo><AliquotaIVA>0.00</AliquotaIVA><Natura>N2.2</Natura><ImponibileImporto>{total}</ImponibileImporto><Imposta>0.00</Imposta></DatiRiepilogo>
    </DatiBeniServizi>
    <DatiPagamento><CondizioniPagamento>TP02</CondizioniPagamento><DettaglioPagamento><ModalitaPagamento>MP05</ModalitaPagamento><DataScadenzaPagamento>{date}</DataScadenzaPagamento><ImportoPagamento>{total}</ImportoPagamento></DettaglioPagamento></DatiPagamento>
  </FatturaElettronicaBody>
</p:FatturaElettronica>"
    )
    .into_bytes()
}

fn first() -> Vec<u8> {
    fee_note("FPR 1/26", "2026-01-30", "959.54", "2.00", "38.46", "1000.00")
}

fn second() -> Vec<u8> {
    fee_note("FPR 2/26", "2026-02-27", "478.77", "2.00", "19.23", "500.00")
}

fn books() -> (Db, i64, i64) {
    let db = Db::open_in_memory().unwrap();
    let fees = db.insert_category("Fees", None, true).unwrap();
    let fund = db.insert_category("Pension fund", None, true).unwrap();
    (db, fees, fund)
}

fn balance(db: &Db, ledger: i64) -> Cents {
    db.ledger_accounts().unwrap().into_iter().find(|a| a.id == ledger).unwrap().balances.iter().map(|b| b.amount).sum()
}

#[test]
fn a_fee_note_is_read_with_its_number_lines_and_contribution() {
    let inv = parse("a.xml", &first()).unwrap();
    assert_eq!((inv.series.as_str(), inv.number, inv.total), ("FPR", 1, 100_000));
    assert_eq!(inv.fund, Some(("TC04".to_string(), 3_846)));
    assert_eq!((inv.lines.len(), inv.fund_lines), (3, 1));
    assert_eq!(inv.customer.name, "Cliente Esempio S.r.l.");
    assert_eq!(totals(&inv.lines).unwrap().total, inv.total);
}

#[test]
fn numbers_are_split_into_series_and_number() {
    assert_eq!(split_number("FPR 1/26", 2026), Some(("FPR".into(), 1)));
    assert_eq!(split_number("12/2026", 2026), Some((String::new(), 12)));
    assert_eq!(split_number("A-7", 2026), Some(("A".into(), 7)));
    assert_eq!(split_number("2025/3", 2026), Some(("2025".into(), 3)));
    assert_eq!(split_number("senza", 2026), None);
    assert_eq!(split_number("FPR 0/26", 2026), None);
}

#[test]
fn imported_fee_notes_are_issued_with_their_numbers_and_owed_by_the_customer() {
    let (db, fees, fund) = books();
    let invoices = vec![parse("b.xml", &second()).unwrap(), parse("a.xml", &first()).unwrap()];
    let preview = db.import_einvoices(invoices.clone(), fees, Some(fund), true).unwrap();
    assert!(preview.iter().all(|r| r.outcome == "new" && r.id.is_none()));
    assert!(db.customers().unwrap().is_empty());
    let done = db.import_einvoices(invoices.clone(), fees, Some(fund), false).unwrap();
    assert_eq!(done.iter().map(|r| r.number_text.as_str()).collect::<Vec<_>>(), ["FPR 1/26", "FPR 2/26"]);
    let receivable = db.system_ledger(crate::invoices::RECEIVABLES).unwrap();
    assert_eq!(balance(&db, receivable), 150_000);
    assert_eq!(-balance(&db, db.category_ledger(Some(fund)).unwrap()), 3_846 + 1_923);
    let doc = db.document(done[0].id.unwrap()).unwrap();
    assert_eq!((doc.number, doc.series.as_str()), (Some(1), "FPR"));
    assert_eq!(db.customers().unwrap().len(), 1);
    // A second import finds them in the books and writes nothing.
    let again = db.import_einvoices(invoices, fees, Some(fund), false).unwrap();
    assert!(again.iter().all(|r| r.outcome == "present"));
    assert_eq!(balance(&db, receivable), 150_000);
    assert_sound(&db, "imported fee notes");
}

#[test]
fn a_number_out_of_order_or_a_wrong_total_writes_nothing() {
    let (db, fees, _) = books();
    let gap = db.import_einvoices(vec![parse("b.xml", &second()).unwrap()], fees, None, false);
    assert!(gap.is_err());
    let wrong = fee_note("FPR 2/26", "2026-02-27", "478.77", "2.00", "19.23", "501.00");
    let both = vec![parse("a.xml", &first()).unwrap(), parse("b.xml", &wrong).unwrap()];
    assert!(db.import_einvoices(both, fees, None, false).is_err());
    assert!(db.customers().unwrap().is_empty());
    assert_eq!(db.next_invoice_number("FPR", 2026).unwrap(), 1);
}

#[test]
fn an_invoice_already_there_with_another_total_is_refused() {
    let (db, fees, _) = books();
    db.import_einvoices(vec![parse("a.xml", &first()).unwrap()], fees, None, false).unwrap();
    let other = fee_note("FPR 1/26", "2026-01-30", "1959.54", "2.00", "38.46", "2000.00");
    assert!(db.import_einvoices(vec![parse("a.xml", &other).unwrap()], fees, None, false).is_err());
}

#[test]
fn a_zip_of_invoices_is_read_entry_by_entry() {
    let mut w = craft_zip::Writer::new();
    w.add("XML/a.xml", &first(), craft_zip::Compression::Deflated).unwrap();
    w.add("XML/b.xml", &second(), craft_zip::Compression::Deflated).unwrap();
    w.add("readme.txt", b"not an invoice", craft_zip::Compression::Stored).unwrap();
    let zip = w.finish().unwrap();
    let read = read_bytes("export.zip", &zip).unwrap();
    assert_eq!(read.iter().map(|i| i.number).collect::<Vec<_>>(), [1, 2]);
    let mut signed = craft_zip::Writer::new();
    signed.add("a.xml.p7m", b"signed", craft_zip::Compression::Stored).unwrap();
    assert!(read_bytes("signed.zip", &signed.finish().unwrap()).is_err());
}

#[test]
fn what_is_not_imported_yet_is_refused() {
    let note = String::from_utf8(first()).unwrap();
    let credit = note.replace("TD06", "TD04");
    assert!(parse("c.xml", credit.as_bytes()).is_err());
    let withheld =
        note.replace("<DatiBollo>", "<DatiRitenuta><TipoRitenuta>RT01</TipoRitenuta></DatiRitenuta><DatiBollo>");
    assert!(parse("r.xml", withheld.as_bytes()).is_err());
}

#[test]
fn hostile_files_are_errors_and_never_panics() {
    let good = first();
    let mut inputs: Vec<Vec<u8>> = vec![Vec::new(), b"PK".to_vec(), b"PK\x03\x04junk".to_vec(), b"<a/>".to_vec()];
    for cut in (0..good.len()).step_by(97) {
        inputs.push(good.get(..cut).unwrap_or_default().to_vec());
    }
    let text = String::from_utf8(good).unwrap();
    for (from, to) in
        [("1000.00", "99999999999999999999.99"), ("2026-01-30", "2026-13-45"), ("FPR 1/26", "/"), ("0.00", "-5")]
    {
        inputs.push(text.replace(from, to).into_bytes());
    }
    let (db, fees, _) = books();
    for i in inputs {
        if let Ok(read) = read_bytes("x", &i) {
            let _ = db.import_einvoices(read, fees, None, true);
        }
    }
}

/// A preview goes through every check the import makes: an expense category, refused when writing, is refused in
/// the preview too, and the books are left as they were.
#[test]
fn a_preview_makes_the_checks_of_the_import() {
    let (db, fees, _) = books();
    let spending = db.category_by_path("Rent", false, true).unwrap();
    let invoices = vec![parse("a.xml", &first()).unwrap()];
    assert!(db.import_einvoices(invoices.clone(), spending, None, true).is_err());
    let preview = db.import_einvoices(invoices, fees, None, true).unwrap();
    assert!(preview.iter().all(|r| r.outcome == "new" && r.id.is_none()));
    assert!(db.customers().unwrap().is_empty());
    assert_eq!(db.next_invoice_number("FPR", 2026).unwrap(), 1);
    assert_sound(&db, "a preview");
}

/// A customer with the VAT number of the invoice is chosen over one that only shares its tax code, whatever their
/// names.
#[test]
fn the_vat_number_finds_the_customer_first() {
    let (db, fees, _) = books();
    let by_code = db
        .save_customer(&Customer { name: "Alpha".into(), tax_code: "RSSMRA80A01H501U".into(), ..Default::default() })
        .unwrap();
    let by_vat = db
        .save_customer(&Customer { name: "Zeta".into(), vat_number: "00000000001".into(), ..Default::default() })
        .unwrap();
    let note = String::from_utf8(first())
        .unwrap()
        .replace("</IdFiscaleIVA>", "</IdFiscaleIVA><CodiceFiscale>RSSMRA80A01H501U</CodiceFiscale>");
    let done = db.import_einvoices(vec![parse("a.xml", note.as_bytes()).unwrap()], fees, None, false).unwrap();
    let doc = db.document(done[0].id.unwrap()).unwrap();
    assert_eq!(doc.customer_id, by_vat);
    assert_ne!(doc.customer_id, by_code);
}

/// A series with "/" in it is refused rather than written as another series.
#[test]
fn a_series_the_books_cannot_hold_is_refused() {
    let (db, fees, _) = books();
    let note = String::from_utf8(first()).unwrap().replace("FPR 1/26", "A/B 1/26");
    let inv = parse("s.xml", note.as_bytes()).unwrap();
    assert_eq!(inv.series, "A/B");
    assert!(db.import_einvoices(vec![inv.clone()], fees, None, true).is_err());
    assert!(db.import_einvoices(vec![inv], fees, None, false).is_err());
}

/// Two copies of a new invoice in one file: the preview says the second is in the books, as the import would,
/// and names no invoice that the preview took back.
#[test]
fn a_preview_of_two_copies_names_no_invoice() {
    let (db, fees, _) = books();
    let copy = parse("a.xml", &first()).unwrap();
    let preview = db.import_einvoices(vec![copy.clone(), copy], fees, None, true).unwrap();
    assert_eq!(preview.iter().map(|r| r.outcome).collect::<Vec<_>>(), ["new", "present"]);
    assert!(preview.iter().all(|r| r.id.is_none()));
}

# Importare un estratto conto

**⬇ Importa** (Ctrl/⌘+I), **File › Importa un estratto conto…**, oppure un file trascinato sulla finestra.

CashCraft legge:

- i file **CSV ed Excel** (.xls, .xlsx) esportati dall'home banking, anche italiani: trova da solo il separatore, le righe di intestazione, le colonne di date, descrizione e importo, gli importi e le date all'italiana;
- gli estratti **OFX** di conti correnti e carte di credito;
- le liste movimenti in **PDF** di alcune banche e gli estratti conto delle carte di credito.

## Come si procede

1. Si sceglie il file e il conto in cui va.
2. L'anteprima mostra le righe come saranno scritte. Colonne, ordine delle date, decimali e segno si possono cambiare a mano; CashCraft li ricorda per il file successivo con le stesse intestazioni nello stesso conto.
3. Le righe già presenti vengono riconosciute e non sono importate due volte. Una riga che potrebbe essere già arrivata da un altro file viene mostrata, e si decide se è la stessa.
4. **Importa** scrive i movimenti. Le regole automatiche danno loro categoria, etichette e un beneficiario più leggibile.

Quello che ha scritto la banca resta sempre: le regole cambiano solo ciò che si vede.

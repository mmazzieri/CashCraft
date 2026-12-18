import SwiftUI
import UniformTypeIdentifiers

/// The files the engine reads as statements; it tells them apart by their contents.
let statementTypes: [UTType] = [.pdf, .commaSeparatedText, .tabSeparatedText, .plainText]
    + ["xls", "xlsx", "excel", "ofx", "qfx"].compactMap { UTType(filenameExtension: $0) }

/// The statements received: for each, what it is and the account it goes into; then all are imported together.
struct ImportView: View {
    @EnvironmentObject var books: Books

    /// Every statement that can be read has its account and was tried.
    private var enabled: Bool {
        let readable = books.incoming.filter { $0.failure == nil }
        return !books.busy && !readable.isEmpty && readable.allSatisfy(\.ready)
    }

    var body: some View {
        NavigationStack {
            Form {
                Status()
                ForEach($books.incoming) { $item in
                    Section(item.name) { IncomingFields(item: $item) }
                }
            }
            .navigationTitle("Import statements")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Close") { books.discardAll() } }
                ToolbarItem(placement: .confirmationAction) {
                    if books.busy { ProgressView() } else { Button("Import") { books.importAll() }.disabled(!enabled) }
                }
            }
        }
        .interactiveDismissDisabled()
    }
}

struct IncomingFields: View {
    @EnvironmentObject var books: Books
    @Binding var item: Incoming

    var body: some View {
        if let failure = item.failure {
            Text("Cannot be imported: \(failure)")
        } else {
            VStack(alignment: .leading, spacing: 4) {
                if item.card { Text("Credit card statement").font(.headline) }
                Text("\(item.rows) transactions, from \(item.first) to \(item.last), total \(show(item.sum))")
                let account = [item.bank, item.iban].filter { !$0.isEmpty }.joined(separator: " · ")
                if !account.isEmpty { Text(account).font(.footnote).foregroundStyle(.secondary) }
                ForEach(item.problems.prefix(3), id: \.self) { Text("Line not read: \($0)").font(.footnote) }
            }
            .accessibilityElement(children: .combine)
            Picker("Account", selection: Binding(get: { item.destination }, set: { books.destine(item.id, $0) })) {
                Text("Choose").tag(Destination.none)
                ForEach(books.shown.accounts) { Text($0.name).tag(Destination.account($0.id)) }
                Text("New account").tag(Destination.new)
            }
            if item.destination == .new {
                TextField("Name of the new account", text: $item.newName)
                if item.opening != nil || !item.iban.isEmpty {
                    Text("It is made with the IBAN and the opening balance of the list.").font(.footnote)
                }
            }
            if let refused = item.refused {
                Text("It would not be imported: \(refused)")
            } else if let adding = item.adding {
                Text("\(adding) to import, \(item.present) already in the books")
            }
            if !item.likely.isEmpty {
                Text("These rows may be in the books already. Switched on, a row is not imported again.").font(.footnote)
                ForEach($item.likely) { $row in
                    Toggle(isOn: $row.skip) {
                        VStack(alignment: .leading) {
                            Text("\(row.date) \(row.payee) \(show(row.amount))")
                            Text("In the books: \(row.existingDate) \(row.existingPayee)").font(.footnote).foregroundStyle(.secondary)
                        }
                    }
                }
            }
        }
        Button("Leave out", role: .destructive) { books.discard(item.id) }
    }
}

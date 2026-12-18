import SwiftUI

@main
struct CashCraftApp: App {
    @StateObject private var books = Books()
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            RootView()
                .environmentObject(books)
                // A statement shared from another app, or opened with CashCraft in Files.
                .onOpenURL { books.receive([$0]) }
        }
        .onChange(of: phase) { now in
            if now == .active { books.reload() }
        }
    }
}

// A native screen in place of one page: the example of docs/mobile.md, for examples/invoicing.
// The test of the iOS project puts this file where the generated Screens.swift was and builds.
import SwiftUI

@MainActor
func nativeScreen(for page: Page, shell: Shell) -> AnyView? {
    switch page {
    case .customersList:
        return AnyView(CustomersScreen(shell: shell))
    default:
        return nil
    }
}

/// customers/list as a native list. The data is the page's own output through the typed
/// client, kept up to date by the page's live stream; a row opens the customer's page.
struct CustomersScreen: View {
    @ObservedObject var shell: Shell
    @State private var customers: [CustomersListCustomersRow] = []
    @State private var problem: String?

    var body: some View {
        List(customers, id: \.id) { customer in
            Button {
                shell.open(.customersShow(CustomersShowInput(id: customer.id)))
            } label: {
                VStack(alignment: .leading, spacing: 2) {
                    Text(customer.name)
                    Text(customer.email).font(.footnote).foregroundStyle(.secondary)
                }
            }
            .tint(.primary)
        }
        .overlay {
            if let problem {
                Text(problem).foregroundStyle(.secondary)
            }
        }
        .navigationTitle("Customers")
        // Starts again whenever the shell reloads its pages, which it does after a sign-in.
        .task(id: shell.generation) {
            for await result in shell.client.watchCustomersList() {
                switch result {
                case .success(let page):
                    customers = page.customers
                    problem = nil
                case .failure(.unauthorized):
                    shell.signIn()
                case .failure(let error):
                    problem = error.failure.message
                }
            }
        }
    }
}

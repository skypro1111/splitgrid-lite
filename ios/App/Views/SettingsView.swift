import SplitGridKit
import SwiftUI

struct SettingsView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    /// Shown as a sheet (from the sign-in screen) rather than as a tab: it has Close, and Save closes it.
    var inSheet = true
    @State private var relayURL = ""
    @State private var devMode = false
    @State private var confirmSignOut = false

    private var urlError: String? {
        do {
            _ = try relayTarget(relayURL, devMode: devMode)
            return nil
        } catch {
            return error.description
        }
    }

    private var changed: Bool { relayURL != model.settings.relayURL || devMode != model.settings.devMode }

    var body: some View {
        @Bindable var settings = model.settings
        NavigationStack {
            Form {
                Section("Account") {
                    switch model.authPhase {
                    case .signedIn(let user):
                        LabeledContent("Signed in as", value: user?.display.isEmpty == false ? user!.display : "WorkOS account")
                        Button("Sign out", role: .destructive) { confirmSignOut = true }
                    case .dev:
                        LabeledContent("Dev mode", value: "no sign-in")
                    default:
                        Text("Not signed in").foregroundStyle(.secondary)
                    }
                }
                Section {
                    TextField("https://stream.splitgrid.dev", text: $relayURL)
                        .keyboardType(.URL)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .font(.body.monospaced())
                    Toggle("Dev mode", isOn: $devMode)
                    if let e = urlError { Text(e).font(.footnote).foregroundStyle(.red) }
                    Button("Reset to default") { relayURL = defaultRelayURL }
                        .disabled(relayURL == defaultRelayURL)
                } header: {
                    Text("Relay")
                } footer: {
                    Text("Dev mode allows a local relay at http://localhost:<port> started with DEV_FAKE_AUTH=1; it signs in with the token \"dev\". Any other relay needs https and a WorkOS sign-in.")
                }
                Section {
                    Toggle("Notify me", isOn: $settings.notify)
                } footer: {
                    Text("While the app runs, it notifies you when a session needs a permission or an answer, or finishes. There is no push while it is closed.")
                }
                Section("About") {
                    LabeledContent("Version", value: Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "–")
                    LabeledContent("Protocol", value: "v1")
                }
            }
            .tabBarOnScroll(when: !inSheet)
            .navigationTitle("Settings")
            .navigationBarTitleDisplayMode(inSheet ? .inline : .large)
            .toolbar {
                if inSheet {
                    ToolbarItem(placement: .cancellationAction) { Button("Close") { dismiss() } }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Save") {
                        Task {
                            await model.applySettings(relayURL: relayURL.trimmingCharacters(in: .whitespacesAndNewlines), devMode: devMode)
                            if inSheet { dismiss() }
                        }
                    }
                    .disabled(!changed || urlError != nil)
                }
            }
            .confirmationDialog("Sign out of SplitGrid Remote?", isPresented: $confirmSignOut, titleVisibility: .visible) {
                Button("Sign out", role: .destructive) {
                    Task {
                        await model.signOut()
                        if inSheet { dismiss() }
                    }
                }
            }
            .onAppear {
                relayURL = model.settings.relayURL
                devMode = model.settings.devMode
            }
        }
    }
}

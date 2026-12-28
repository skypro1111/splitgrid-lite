import SplitGridKit
import SwiftUI

struct SettingsView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    /// Shown as a sheet (from the sign-in screen) rather than as a tab: it has Close, and Save closes it.
    var inSheet = true
    @State private var relayURL = ""
    @State private var devMode = false
    /// The agent commands as typed, by agent; saved by Save.
    @State private var commands: [String: String] = [:]
    @State private var confirmSignOut = false

    private var urlError: String? {
        do {
            _ = try relayTarget(relayURL, devMode: devMode)
            return nil
        } catch {
            return error.description
        }
    }

    private var relayChanged: Bool { relayURL != model.settings.relayURL || devMode != model.settings.devMode }
    private var commandsChanged: Bool { cleanAgentCommands(commands) != model.settings.agentCommands }
    private var canSave: Bool { (relayChanged || commandsChanged) && (!relayChanged || urlError == nil) }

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
                Section("Appearance") {
                    Picker("Theme", selection: $settings.appearance) {
                        ForEach(Appearance.allCases) { a in Text(a.label).tag(a) }
                    }
                    .pickerStyle(.segmented)
                }
                AgentCommandsSection(commands: $commands)
                NotifySection()
                Section("About") {
                    LabeledContent("Version", value: Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "–")
                    LabeledContent("Protocol", value: "v1")
                }
            }
            .scrollDismissesKeyboard(.immediately)
            .background(KeyboardDismissOnTap())
            .tabBarOnScroll(when: !inSheet)
            .sgScreen()
            .navigationTitle("Settings")
            .navigationBarTitleDisplayMode(inSheet ? .inline : .large)
            .toolbar {
                if inSheet {
                    ToolbarItem(placement: .cancellationAction) { Button("Close") { dismiss() } }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Save") {
                        commands = cleanAgentCommands(commands)
                        if commandsChanged { model.settings.agentCommands = commands }
                        Task {
                            // It reconnects: only for a change of the relay.
                            if relayChanged { await model.applySettings(relayURL: relayURL.trimmingCharacters(in: .whitespacesAndNewlines), devMode: devMode) }
                            if inSheet { dismiss() }
                        }
                    }
                    .disabled(!canSave)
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
                commands = model.settings.agentCommands
            }
        }
    }
}

/// The "Notify me" switch, and native pushes when the relay can send them (PROTOCOL.md, "Push").
private struct NotifySection: View {
    @Environment(AppModel.self) private var model
    @State private var busy = false
    @State private var message: (text: String, error: Bool)?

    var body: some View {
        @Bindable var settings = model.settings
        Section {
            Toggle("Notify me", isOn: $settings.notify)
                .onChange(of: settings.notify) { Task { await model.syncDevice() } }
            Toggle(
                isOn: Binding(
                    get: { model.mutes.all },
                    set: { model.setMutedAll($0) }
                )
            ) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Mute all notifications")
                    Text("Syncs with SplitGrid Lite and your other devices.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
            .disabled(model.target == nil)
            if model.pushRoute == .native {
                LabeledContent("Push notifications", value: "On")
                Button("Send a test push") {
                    busy = true
                    Task {
                        let error = await model.testPush()
                        message = error.map { ($0, true) } ?? ("Sent. Tapping it opens SplitGrid.", false)
                        busy = false
                    }
                }
                .disabled(busy)
            } else if let problem = model.nativePushProblem, settings.notify {
                Text(problem).font(.footnote).foregroundStyle(.secondary)
                if problem.contains("iOS Settings") {
                    Button("Open iOS Settings") {
                        if let url = URL(string: UIApplication.openNotificationSettingsURLString) { UIApplication.shared.open(url) }
                    }
                }
            }
            if let m = message { Text(m.text).font(.footnote).foregroundStyle(m.error ? .red : .secondary) }
        } header: {
            Text("Notifications")
        } footer: {
            Text(footer)
        }
        .task { _ = await model.loadPush() }
    }

    private var footer: String {
        let local = "It notifies you when a session needs a permission or an answer, or finishes."
        if model.pushRoute == .native {
            return local + " While the app is in front it shows the notification itself; otherwise the relay pushes it to this phone through Apple's push service."
        }
        return local + " While the app runs it shows them itself; while it is closed, only a relay that can push sends them."
    }
}

/// The command "New agent" starts each agent with, typed; saved by the screen's Save.
private struct AgentCommandsSection: View {
    @Environment(AppModel.self) private var model
    @Binding var commands: [String: String]

    var body: some View {
        let launchers = model.view.producers.values.flatMap { $0.launchers ?? [] }
        Section {
            ForEach(commandAgents(launchers), id: \.self) { agent in
                LabeledContent(agentLabel(agent)) {
                    TextField(defaultCommand(agent), text: Binding(get: { commands[agent] ?? "" }, set: { commands[agent] = $0 }))
                        .multilineTextAlignment(.trailing)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .submitLabel(.done)
                        .font(.body.monospaced())
                }
                if !launchers.isEmpty, let cmd = cleanAgentCommands(commands)[agent], !offersCommand(launchers, agent: agent, cmd: cmd) {
                    Text("No open window offers \(cmd) for \(agentLabel(agent)), so its default is used. Add it on the Mac: Settings → Remote → Launch commands.")
                        .font(.footnote).foregroundStyle(.orange)
                }
            }
        } header: {
            Text("Agent commands")
        } footer: {
            Text("What \"New agent\" types to start each agent: its own command, or one of your wrappers (aliases and functions from your shell startup files). Empty: the agent's own.")
        }
    }
}

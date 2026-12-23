import AuthenticationServices
import SplitGridKit
import SwiftUI

struct LoginView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.webAuthenticationSession) private var webAuth
    @State private var showSettings = false

    var body: some View {
        NavigationStack {
            VStack(spacing: 24) {
                Spacer()
                Image("Logo")
                    .resizable()
                    .scaledToFit()
                    .frame(width: 96, height: 96)
                    .foregroundStyle(.primary)
                    .accessibilityHidden(true)
                VStack(spacing: 8) {
                    Text("SplitGrid Remote").font(.largeTitle.bold())
                    Text("See and drive the coding agents running in your SplitGrid Lite windows.")
                        .font(.body)
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                }
                if let e = model.loginError ?? model.settingsError {
                    Text(e).font(.footnote).foregroundStyle(.red).multilineTextAlignment(.center)
                }
                Spacer()
                Button {
                    Task { await signIn() }
                } label: {
                    HStack {
                        if model.signingIn { ProgressView().tint(.white) }
                        Text("Sign in")
                    }
                    .frame(maxWidth: .infinity)
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.large)
                .disabled(model.signingIn || model.settingsError != nil)
                Text("Use the same account as in SplitGrid Lite → Settings → Remote.")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
            }
            .padding(24)
            .sgScreen()
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) {
                    Button("Settings", systemImage: "gearshape") { showSettings = true }
                }
            }
            .sheet(isPresented: $showSettings) { SettingsView() }
        }
    }

    private func signIn() async {
        let pkce = PKCE.random()
        model.signingIn = true
        model.loginError = nil
        do {
            let url = try await webAuth.authenticate(
                using: authorizeURL(pkce: pkce), callback: .customScheme(WorkOS.scheme), preferredBrowserSession: nil, additionalHeaderFields: [:])
            await model.completeLogin(callback: url, pkce: pkce)
        } catch let e as ASWebAuthenticationSessionError where e.code == .canceledLogin {
            model.signingIn = false
        } catch {
            model.signingIn = false
            model.loginError = "Sign-in failed: \(error.localizedDescription)"
        }
    }
}

import SplitGridKit
import SwiftUI

/// "+ Workspace": an optional name and folder, then `wsCreate`. Closes on success; the new workspace shows up in
/// the window's list.
struct NewWorkspaceSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let producerId: String
    @State private var name = ""
    @State private var cwd: String?
    @State private var picking = false
    @State private var tracked: TrackedCmd?

    var body: some View {
        let phase = model.phase(tracked)
        NavigationStack {
            Form {
                Section {
                    TextField(cwd == nil ? "Name (optional)" : "Name (default: the folder's name)", text: $name)
                        .onChange(of: name) { _, v in if v.count > 100 { name = String(v.prefix(100)) } }
                }
                Section("Folder") {
                    Button {
                        picking = true
                    } label: {
                        HStack {
                            Image(systemName: "folder")
                            Text(cwd ?? "No folder").font(cwd == nil ? .body : .callout.monospaced()).foregroundStyle(cwd == nil ? .secondary : .primary)
                                .lineLimit(1).truncationMode(.head)
                            Spacer()
                            Text("Choose…")
                        }
                    }
                    if cwd != nil { Button("Clear folder", role: .destructive) { cwd = nil } }
                }
                if case .error? = phase {
                    Section { StatusLine(kind: .error(phase?.errorText ?? "")) }
                }
            }
            .sgScreen()
            .navigationTitle("New workspace")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    if phase?.isPending == true {
                        ProgressView()
                    } else {
                        Button("Create") {
                            let n = name.trimmingCharacters(in: .whitespacesAndNewlines)
                            tracked = model.track(.wsCreate(name: n.isEmpty ? nil : n, cwd: cwd), producerId: producerId)
                        }
                    }
                }
            }
            .sheet(isPresented: $picking) {
                FolderPickerSheet(producerId: producerId, start: cwd, title: "Folder for the new workspace") { cwd = $0 }
            }
            .onChange(of: phase) { _, p in if case .ok? = p { dismiss() } }
        }
        .presentationDetents([.medium, .large])
    }
}

struct RenameSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let producerId: String
    let workspace: WorkspaceNode
    @State private var name = ""
    @State private var tracked: TrackedCmd?
    @FocusState private var focused: Bool

    var body: some View {
        let phase = model.phase(tracked)
        let v = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let ok = !v.isEmpty && v != workspace.name
        NavigationStack {
            Form {
                TextField("Name", text: $name)
                    .focused($focused)
                    .submitLabel(.done)
                    .onSubmit { if ok { save(v) } }
                    .onChange(of: name) { _, v in if v.count > 100 { name = String(v.prefix(100)) } }
                if case .error? = phase { StatusLine(kind: .error(phase?.errorText ?? "")) }
            }
            .sgScreen()
            .navigationTitle("Rename workspace")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    if phase?.isPending == true { ProgressView() } else { Button("Save") { save(v) }.disabled(!ok) }
                }
            }
            .onAppear {
                name = workspace.name
                focused = true
            }
            .onChange(of: phase) { _, p in if case .ok? = p { dismiss() } }
        }
        .presentationDetents([.height(220), .medium])
    }

    private func save(_ v: String) {
        tracked = model.track(.wsRename(workspaceId: workspace.id, name: v), producerId: producerId)
    }
}

/// Browse the window's folders with `listDir` and pick one. Opens at `start`, falling back to home if that can't be
/// listed.
struct FolderPickerSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let producerId: String
    let start: String?
    let title: String
    let onPick: (String) -> Void

    @State private var tracked: TrackedCmd?
    @State private var listing: DirListing?
    @State private var typed = ""
    @State private var note: String?
    @State private var fellBack = false

    private func load(_ path: String?) {
        note = nil
        tracked = model.track(.listDir(path: path), producerId: producerId)
    }

    var body: some View {
        let phase = model.phase(tracked)
        let loading = phase?.isPending == true
        NavigationStack {
            List {
                Section {
                    HStack {
                        TextField("/path or ~/path", text: $typed)
                            .font(.callout.monospaced())
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                            .submitLabel(.go)
                            .onSubmit { go() }
                        Button("Go") { go() }.disabled(typed.trimmingCharacters(in: .whitespaces).isEmpty)
                    }
                    if let listing {
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack(spacing: 4) {
                                let cs = crumbs(listing.path, home: listing.home)
                                ForEach(Array(cs.enumerated()), id: \.offset) { i, c in
                                    if i > 0 && cs[i - 1].label != "/" { Text("/").foregroundStyle(.tertiary) }
                                    if i == cs.count - 1 {
                                        Text(c.label).fontWeight(.semibold)
                                    } else {
                                        Button(c.label) { load(c.path) }.buttonStyle(.borderless)
                                    }
                                }
                            }
                            .font(.callout.monospaced())
                        }
                    }
                }
                if let note { Section { Text(note).font(.footnote).foregroundStyle(.secondary) } }
                if let e = phase?.errorText { Section { StatusLine(kind: .error(e)) } }
                Section {
                    if loading && listing == nil {
                        HStack { ProgressView(); Text("Loading…").foregroundStyle(.secondary) }
                    }
                    if let listing {
                        if listing.dirs.isEmpty { Text("No subfolders").foregroundStyle(.secondary) }
                        ForEach(listing.dirs, id: \.self) { d in
                            Button {
                                load(joinPath(listing.path, d))
                            } label: {
                                HStack {
                                    Image(systemName: "folder.fill").foregroundStyle(.tint)
                                    Text(d).foregroundStyle(.primary)
                                    Spacer()
                                    Image(systemName: "chevron.right").font(.caption).foregroundStyle(.tertiary)
                                }
                            }
                            .disabled(loading)
                        }
                        if listing.truncated {
                            Text("Only the first \(listing.dirs.count) folders are shown. Type a path to go further.")
                                .font(.footnote).foregroundStyle(.secondary)
                        }
                    }
                }
            }
            .listStyle(.insetGrouped)
            .opacity(loading && listing != nil ? 0.6 : 1)
            .sgScreen()
            .navigationTitle(title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Use") {
                        if let l = listing {
                            onPick(l.path)
                            dismiss()
                        }
                    }
                    .disabled(listing == nil || loading)
                }
                ToolbarItemGroup(placement: .bottomBar) {
                    Button("Up", systemImage: "arrow.up") { if let p = listing?.parent { load(p) } }.disabled(listing?.parent == nil)
                    Button("Home", systemImage: "house") { load(nil) }
                    Spacer()
                    if loading { ProgressView() }
                    if let l = listing { Text(tildePath(l.path, home: l.home)).font(.caption.monospaced()).lineLimit(1).truncationMode(.head) }
                }
            }
            .onAppear {
                typed = start ?? "~"
                load(start)
            }
            .onChange(of: phase) { _, p in
                switch p {
                case .ok(let data)?:
                    if let l = data?.listing {
                        listing = l
                        typed = tildePath(l.path, home: l.home)
                    }
                case .error(let e)?:
                    // The folder it opened at is gone: show home instead, saying why.
                    if listing == nil, let start, !fellBack {
                        fellBack = true
                        load(nil)
                        note = "Couldn't open \(start): \(cmdErrorText(e)) Showing your home folder."
                    }
                default: break
                }
            }
        }
    }

    private func go() {
        let p = typed.trimmingCharacters(in: .whitespaces)
        if !p.isEmpty { load(p) }
    }
}

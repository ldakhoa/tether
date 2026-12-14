import SwiftUI

struct SignInScreen: View {
    @Bindable var model: DemoModel
    @FocusState private var focus: Field?
    @Environment(\.colorScheme) private var scheme
    @Environment(\.language) private var language

    private enum Field { case email, password }

    var body: some View {
        let palette = Palette(scheme)
        PhotoScreen(photo: $model.photo, showsActions: false) {
            VStack(alignment: .leading, spacing: 14) {
                Text(language("Welcome back"))
                    .font(.title.weight(.semibold))
                    .titleTracking(-0.5)
                    .foregroundStyle(palette.ink)
                    .accessibilityAddTraits(.isHeader)
                    .accessibilityIdentifier("sign_in_title")
                    .padding(.bottom, 4)
                TextField(language("Email"), text: $model.email)
                    .keyboardType(.emailAddress)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .submitLabel(.next)
                    .focused($focus, equals: .email)
                    .onSubmit { focus = .password }
                    .modifier(FieldStyle())
                    .accessibilityLabel(language("Email"))
                    .accessibilityIdentifier("email")
                SecureField(language("Password"), text: $model.password)
                    .submitLabel(.go)
                    .focused($focus, equals: .password)
                    .onSubmit(signIn)
                    .modifier(FieldStyle())
                    .accessibilityLabel(language("Password"))
                    .accessibilityIdentifier("password")
                if let error = model.signInError {
                    Text(language(error))
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(palette.failInk)
                        .accessibilityIdentifier("sign_in_error")
                }
                PrimaryButton(
                    title: language("Sign in"), identifier: "sign_in", busyTitle: language("Signing in…"), isBusy: model.isSigningIn,
                    action: signIn
                )
                .padding(.top, 2)
            }
        }
    }

    private func signIn() {
        focus = nil
        model.signIn()
    }
}

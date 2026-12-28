package dev.splitgrid.remote.ui.screens

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ExpandLess
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material.icons.filled.GridView
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import dev.splitgrid.remote.state.AppUiState
import dev.splitgrid.remote.ui.theme.MonoFontFamily
import dev.splitgrid.remote.ui.theme.SgColors
import uniffi.sg_remote_core.RelayUrlException
import uniffi.sg_remote_core.defaultRelayUrl
import uniffi.sg_remote_core.relayTarget

@Composable
fun LoginScreen(
    uiState: AppUiState,
    onSignIn: () -> Unit,
    onApplyRelay: (url: String, devMode: Boolean) -> Unit,
) {
    val context = LocalContext.current
    var showAdvanced by remember { mutableStateOf(uiState.settingsError != null) }
    var relayUrl by remember(uiState.settings.relayUrl) { mutableStateOf(uiState.settings.relayUrl) }
    var devMode by remember(uiState.settings.devMode) { mutableStateOf(uiState.settings.devMode) }

    val urlValidationError = remember(relayUrl, devMode) {
        try {
            relayTarget(relayUrl, devMode)
            null
        } catch (e: RelayUrlException) {
            when (e) {
                is RelayUrlException.Invalid -> "Enter the relay's address, like https://stream.splitgrid.dev."
                is RelayUrlException.Insecure -> "The relay must use https. Plain http is allowed only for localhost in dev mode."
            }
        }
    }
    val relayChanged = relayUrl.trim() != uiState.settings.relayUrl || devMode != uiState.settings.devMode

    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(SgColors.Background)
            .imePadding(),
    ) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 24.dp, vertical = 32.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.Center,
        ) {
            Spacer(modifier = Modifier.height(32.dp))
            Surface(
                modifier = Modifier.size(84.dp),
                color = SgColors.SurfaceElevated,
                shape = RoundedCornerShape(22.dp),
            ) {
                Box(contentAlignment = Alignment.Center) {
                    Icon(
                        imageVector = Icons.Default.GridView,
                        contentDescription = null,
                        tint = SgColors.Accent,
                        modifier = Modifier.size(46.dp),
                    )
                }
            }

            Spacer(modifier = Modifier.height(20.dp))
            Text(
                text = "SplitGrid Remote",
                style = MaterialTheme.typography.headlineMedium,
                fontWeight = FontWeight.Bold,
                color = SgColors.TextPrimary,
            )
            Spacer(modifier = Modifier.height(8.dp))
            Text(
                text = "See and drive the coding agents and SSH terminals running in your SplitGrid Lite windows.",
                style = MaterialTheme.typography.bodyMedium,
                color = SgColors.TextSecondary,
                textAlign = TextAlign.Center,
            )

            val err = uiState.loginError ?: uiState.settingsError
            if (!err.isNullOrBlank()) {
                Spacer(modifier = Modifier.height(16.dp))
                Surface(
                    color = SgColors.Error.copy(alpha = 0.14f),
                    shape = RoundedCornerShape(10.dp),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        text = err,
                        color = SgColors.Error,
                        style = MaterialTheme.typography.bodySmall,
                        textAlign = TextAlign.Center,
                        modifier = Modifier.padding(12.dp),
                    )
                }
            }

            Spacer(modifier = Modifier.height(32.dp))

            Button(
                onClick = onSignIn,
                enabled = !uiState.signingIn && uiState.settingsError == null,
                modifier = Modifier
                    .fillMaxWidth()
                    .height(52.dp),
                shape = RoundedCornerShape(12.dp),
                colors = ButtonDefaults.buttonColors(
                    containerColor = SgColors.Accent,
                    contentColor = Color(0xFF0A192F),
                ),
            ) {
                if (uiState.signingIn) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(20.dp),
                        strokeWidth = 2.dp,
                        color = Color(0xFF0A192F),
                    )
                } else {
                    Text(
                        text = "Sign in with WorkOS / Google",
                        style = MaterialTheme.typography.titleSmall,
                        fontWeight = FontWeight.SemiBold,
                    )
                }
            }

            Spacer(modifier = Modifier.height(10.dp))
            Text(
                text = "Use the same account as in SplitGrid Lite → Settings → Remote.",
                style = MaterialTheme.typography.bodySmall,
                color = SgColors.TextSecondary,
                textAlign = TextAlign.Center,
            )

            Spacer(modifier = Modifier.height(24.dp))

            TextButton(onClick = { showAdvanced = !showAdvanced }) {
                Text(
                    text = "Custom Relay (Advanced / Dev)",
                    color = SgColors.TextSecondary,
                )
                Icon(
                    imageVector = if (showAdvanced) Icons.Default.ExpandLess else Icons.Default.ExpandMore,
                    contentDescription = null,
                    tint = SgColors.TextSecondary,
                )
            }

            AnimatedVisibility(visible = showAdvanced) {
                Surface(
                    color = SgColors.Surface,
                    shape = RoundedCornerShape(14.dp),
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(top = 8.dp),
                ) {
                    Column(
                        modifier = Modifier.padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        OutlinedTextField(
                            value = relayUrl,
                            onValueChange = { relayUrl = it },
                            label = { Text("Relay URL") },
                            placeholder = { Text(defaultRelayUrl()) },
                            singleLine = true,
                            textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = MonoFontFamily),
                            modifier = Modifier.fillMaxWidth(),
                        )
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            Column(modifier = Modifier.weight(1f)) {
                                Text("Dev mode", style = MaterialTheme.typography.bodyMedium)
                                Text(
                                    "Allow http://localhost:<port> with DEV_FAKE_AUTH=1",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = SgColors.TextSecondary,
                                )
                            }
                            Switch(checked = devMode, onCheckedChange = { devMode = it })
                        }
                        if (urlValidationError != null) {
                            Text(
                                text = urlValidationError,
                                style = MaterialTheme.typography.bodySmall,
                                color = SgColors.Error,
                            )
                        }
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            TextButton(
                                onClick = {
                                    relayUrl = defaultRelayUrl()
                                    devMode = false
                                },
                                enabled = relayUrl != defaultRelayUrl() || devMode,
                            ) {
                                Text("Reset default")
                            }
                            Button(
                                onClick = { onApplyRelay(relayUrl.trim(), devMode) },
                                enabled = urlValidationError == null && (relayChanged || devMode),
                            ) {
                                Text(if (devMode) "Connect Dev" else "Save Relay")
                            }
                        }
                    }
                }
            }
        }
    }
}

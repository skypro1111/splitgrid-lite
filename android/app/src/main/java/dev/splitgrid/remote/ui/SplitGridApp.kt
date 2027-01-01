package dev.splitgrid.remote.ui

import android.net.Uri
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.Home
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationBarItemDefaults
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.navigation.NavType
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.composable
import androidx.navigation.compose.currentBackStackEntryAsState
import androidx.navigation.compose.rememberNavController
import androidx.navigation.navArgument
import dev.splitgrid.remote.state.AppViewModel
import dev.splitgrid.remote.state.AuthPhase
import dev.splitgrid.remote.ui.components.ConnectionBanner
import dev.splitgrid.remote.ui.components.FilePreviewDialog
import dev.splitgrid.remote.ui.screens.BrowserScreen
import dev.splitgrid.remote.ui.screens.ChatScreen
import dev.splitgrid.remote.ui.screens.HomeScreen
import dev.splitgrid.remote.ui.screens.LoginScreen
import dev.splitgrid.remote.ui.screens.SettingsScreen
import dev.splitgrid.remote.ui.screens.SshTerminalScreen
import dev.splitgrid.remote.ui.screens.WindowScreen
import dev.splitgrid.remote.ui.screens.WindowsScreen
import dev.splitgrid.remote.ui.screens.WorkspaceScreen
import dev.splitgrid.remote.ui.theme.SgColors

private object Routes {
    const val HOME = "home"
    const val DEVICES = "devices"
    const val SETTINGS = "settings"
    const val WINDOW = "window/{producerId}"
    const val WORKSPACE = "workspace/{producerId}/{workspaceId}"
    const val CHAT = "chat/{producerId}/{sessionId}"
    const val SSH = "ssh/{producerId}/{paneId}"
    const val BROWSER = "browser/{producerId}/{paneId}"

    fun window(producerId: String) = "window/${Uri.encode(producerId)}"
    fun workspace(producerId: String, workspaceId: String) =
        "workspace/${Uri.encode(producerId)}/${Uri.encode(workspaceId)}"
    fun chat(producerId: String, sessionId: String) =
        "chat/${Uri.encode(producerId)}/${Uri.encode(sessionId)}"
    fun ssh(producerId: String, paneId: String) =
        "ssh/${Uri.encode(producerId)}/${Uri.encode(paneId)}"
    fun browser(producerId: String, paneId: String) =
        "browser/${Uri.encode(producerId)}/${Uri.encode(paneId)}"
}

@Composable
fun SplitGridApp(viewModel: AppViewModel) {
    val uiState by viewModel.uiState.collectAsState()
    val context = LocalContext.current

    when (uiState.authPhase) {
        AuthPhase.Loading -> {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .background(SgColors.Background),
                contentAlignment = Alignment.Center,
            ) {
                CircularProgressIndicator(color = SgColors.Accent)
            }
        }
        AuthPhase.SignedOut -> {
            LoginScreen(
                uiState = uiState,
                onSignIn = { viewModel.startSignIn(context) },
                onApplyRelay = { url, dev -> viewModel.applyRelaySettings(url, dev) },
            )
        }
        is AuthPhase.SignedIn, AuthPhase.Dev -> {
            MainShell(viewModel = viewModel)
        }
    }
}

@Composable
private fun MainShell(viewModel: AppViewModel) {
    val uiState by viewModel.uiState.collectAsState()
    val navController = rememberNavController()
    val backStackEntry by navController.currentBackStackEntryAsState()
    val currentRoute = backStackEntry?.destination?.route

    // Deep-link navigation from push notifications, pane follower, and newly spawned sessions.
    LaunchedEffect(viewModel) {
        viewModel.navigationEvents.collect { sel ->
            val target = Routes.chat(sel.producerId, sel.sessionId)
            val onChat = navController.currentDestination?.route == Routes.CHAT
            navController.navigate(target) {
                if (onChat) {
                    popUpTo(Routes.CHAT) { inclusive = true }
                }
                launchSingleTop = true
            }
        }
    }

    val showBottomBar = currentRoute in setOf(Routes.HOME, Routes.DEVICES, Routes.SETTINGS, Routes.WINDOW, Routes.WORKSPACE)

    Scaffold(
        containerColor = SgColors.Background,
        bottomBar = {
            if (showBottomBar) {
                NavigationBar(
                    containerColor = SgColors.Surface,
                    contentColor = SgColors.TextPrimary,
                ) {
                    val itemColors = NavigationBarItemDefaults.colors(
                        selectedIconColor = SgColors.Accent,
                        selectedTextColor = SgColors.Accent,
                        unselectedIconColor = SgColors.TextSecondary,
                        unselectedTextColor = SgColors.TextSecondary,
                        indicatorColor = SgColors.Accent.copy(alpha = 0.14f),
                    )
                    NavigationBarItem(
                        selected = currentRoute == Routes.HOME,
                        onClick = {
                            navController.navigate(Routes.HOME) {
                                popUpTo(Routes.HOME) { inclusive = true }
                                launchSingleTop = true
                            }
                        },
                        icon = {
                            BadgedBox(
                                badge = {
                                    if (uiState.totalWaiting > 0) {
                                        Badge(containerColor = SgColors.Waiting, contentColor = Color(0xFF141414)) {
                                            Text(uiState.totalWaiting.toString())
                                        }
                                    }
                                },
                            ) {
                                Icon(Icons.Default.Home, contentDescription = "Recent")
                            }
                        },
                        label = { Text("Recent") },
                        colors = itemColors,
                    )
                    NavigationBarItem(
                        selected = currentRoute in setOf(Routes.DEVICES, Routes.WINDOW, Routes.WORKSPACE),
                        onClick = {
                            navController.navigate(Routes.DEVICES) {
                                popUpTo(Routes.HOME)
                                launchSingleTop = true
                            }
                        },
                        icon = { Icon(Icons.Default.Computer, contentDescription = "Devices") },
                        label = { Text("Devices") },
                        colors = itemColors,
                    )
                    NavigationBarItem(
                        selected = currentRoute == Routes.SETTINGS,
                        onClick = {
                            navController.navigate(Routes.SETTINGS) {
                                popUpTo(Routes.HOME)
                                launchSingleTop = true
                            }
                        },
                        icon = { Icon(Icons.Default.Settings, contentDescription = "Settings") },
                        label = { Text("Settings") },
                        colors = itemColors,
                    )
                }
            }
        },
    ) { outerPadding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(outerPadding),
        ) {
            ConnectionBanner(
                status = uiState.connStatus,
                problem = uiState.connectionProblem,
            )

            NavHost(
                navController = navController,
                startDestination = Routes.HOME,
                modifier = Modifier.weight(1f),
            ) {
                composable(Routes.HOME) {
                    HomeScreen(
                        uiState = uiState,
                        isMuted = { pid, s -> viewModel.isSessionEffectivelyMuted(pid, s) },
                        isMutedDirectly = { pid, sid -> viewModel.isSessionMutedDirectly(pid, sid) },
                        isWorkspaceMuted = { pid, wid -> viewModel.isWorkspaceMuted(pid, wid) },
                        onToggleSessionMute = { pid, sid -> viewModel.toggleSessionMute(pid, sid) },
                        onToggleWorkspaceMute = { pid, wid -> viewModel.toggleWorkspaceMute(pid, wid) },
                        onSetMutedAll = { muted -> viewModel.setMutedAll(muted) },
                        onDismissOutdated = { viewModel.dismissOutdatedBanner() },
                        onOpenSession = { pid, sid -> navController.navigate(Routes.chat(pid, sid)) },
                        onOpenWorkspace = { pid, wid -> navController.navigate(Routes.workspace(pid, wid)) },
                    )
                }

                composable(Routes.DEVICES) {
                    WindowsScreen(
                        uiState = uiState,
                        onSetMutedAll = { muted -> viewModel.setMutedAll(muted) },
                        onOpenWindow = { pid -> navController.navigate(Routes.window(pid)) },
                    )
                }

                composable(Routes.SETTINGS) {
                    SettingsScreen(uiState = uiState, viewModel = viewModel)
                }

                composable(
                    route = Routes.WINDOW,
                    arguments = listOf(navArgument("producerId") { type = NavType.StringType }),
                ) { entry ->
                    val producerId = Uri.decode(entry.arguments?.getString("producerId").orEmpty())
                    WindowScreen(
                        producerId = producerId,
                        uiState = uiState,
                        viewModel = viewModel,
                        onBack = { navController.popBackStack() },
                        onOpenWorkspace = { pid, wid -> navController.navigate(Routes.workspace(pid, wid)) },
                    )
                }

                composable(
                    route = Routes.WORKSPACE,
                    arguments = listOf(
                        navArgument("producerId") { type = NavType.StringType },
                        navArgument("workspaceId") { type = NavType.StringType },
                    ),
                ) { entry ->
                    val producerId = Uri.decode(entry.arguments?.getString("producerId").orEmpty())
                    val workspaceId = Uri.decode(entry.arguments?.getString("workspaceId").orEmpty())
                    WorkspaceScreen(
                        producerId = producerId,
                        workspaceId = workspaceId,
                        uiState = uiState,
                        viewModel = viewModel,
                        onBack = { navController.popBackStack() },
                        onOpenSession = { pid, sid -> navController.navigate(Routes.chat(pid, sid)) },
                        onOpenSsh = { pid, paneId -> navController.navigate(Routes.ssh(pid, paneId)) },
                        onOpenBrowser = { pid, paneId -> navController.navigate(Routes.browser(pid, paneId)) },
                    )
                }

                composable(
                    route = Routes.CHAT,
                    arguments = listOf(
                        navArgument("producerId") { type = NavType.StringType },
                        navArgument("sessionId") { type = NavType.StringType },
                    ),
                ) { entry ->
                    val producerId = Uri.decode(entry.arguments?.getString("producerId").orEmpty())
                    val sessionId = Uri.decode(entry.arguments?.getString("sessionId").orEmpty())
                    ChatScreen(
                        producerId = producerId,
                        sessionId = sessionId,
                        uiState = uiState,
                        viewModel = viewModel,
                        onBack = { navController.popBackStack() },
                        onOpenSession = { pid, sid -> navController.navigate(Routes.chat(pid, sid)) },
                    )
                }

                composable(
                    route = Routes.SSH,
                    arguments = listOf(
                        navArgument("producerId") { type = NavType.StringType },
                        navArgument("paneId") { type = NavType.StringType },
                    ),
                ) { entry ->
                    val producerId = Uri.decode(entry.arguments?.getString("producerId").orEmpty())
                    val paneId = Uri.decode(entry.arguments?.getString("paneId").orEmpty())
                    SshTerminalScreen(
                        producerId = producerId,
                        paneId = paneId,
                        uiState = uiState,
                        viewModel = viewModel,
                        onBack = { navController.popBackStack() },
                    )
                }

                composable(
                    route = Routes.BROWSER,
                    arguments = listOf(
                        navArgument("producerId") { type = NavType.StringType },
                        navArgument("paneId") { type = NavType.StringType },
                    ),
                ) { entry ->
                    val producerId = Uri.decode(entry.arguments?.getString("producerId").orEmpty())
                    val paneId = Uri.decode(entry.arguments?.getString("paneId").orEmpty())
                    BrowserScreen(
                        producerId = producerId,
                        paneId = paneId,
                        uiState = uiState,
                        viewModel = viewModel,
                        onBack = { navController.popBackStack() },
                    )
                }
            }
        }
    }

    uiState.previewFile?.let { ready ->
        FilePreviewDialog(
            ready = ready,
            onDismiss = { viewModel.dismissFilePreview() },
        )
    }

    uiState.muteError?.let { err ->
        AlertDialog(
            onDismissRequest = { viewModel.clearMuteError() },
            containerColor = SgColors.Surface,
            title = { Text("Couldn't change mute") },
            text = { Text(err) },
            confirmButton = {
                TextButton(onClick = { viewModel.clearMuteError() }) { Text("OK") }
            },
        )
    }
}

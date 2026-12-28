package dev.splitgrid.remote.ui.components

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.AutoAwesome
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Code
import androidx.compose.material.icons.filled.Notifications
import androidx.compose.material.icons.filled.NotificationsOff
import androidx.compose.material.icons.filled.Psychology
import androidx.compose.material.icons.filled.Terminal
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.splitgrid.remote.ui.theme.SgColors
import uniffi.sg_remote_core.ConnStatus
import uniffi.sg_remote_core.ProducerState

@Composable
fun StateDot(state: String, modifier: Modifier = Modifier) {
    val color = SgColors.sessionState(state)
    Box(
        modifier = modifier
            .size(if (state == "waiting") 13.dp else 9.dp),
        contentAlignment = Alignment.Center,
    ) {
        if (state == "waiting") {
            Box(
                modifier = Modifier
                    .size(13.dp)
                    .clip(CircleShape)
                    .background(color.copy(alpha = 0.28f)),
            )
        }
        Box(
            modifier = Modifier
                .size(9.dp)
                .clip(CircleShape)
                .background(color),
        )
    }
}

@Composable
fun AgentBadgeIcon(agent: String, size: Dp = 18.dp, modifier: Modifier = Modifier) {
    val icon = when (agent) {
        "claude" -> Icons.Default.Psychology
        "antigravity" -> Icons.Default.AutoAwesome
        "codex" -> Icons.Default.Code
        else -> Icons.Default.Terminal
    }
    Icon(
        imageVector = icon,
        contentDescription = agent,
        tint = SgColors.agentColor(agent),
        modifier = modifier.size(size),
    )
}

@Composable
fun StatePill(state: String, modifier: Modifier = Modifier) {
    val color = SgColors.sessionState(state)
    Surface(
        modifier = modifier,
        color = color.copy(alpha = 0.16f),
        shape = RoundedCornerShape(50),
    ) {
        Text(
            text = (if (state.isBlank()) "unknown" else state).uppercase(),
            color = color,
            style = MaterialTheme.typography.labelSmall,
            fontSize = 10.sp,
            modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
        )
    }
}

@Composable
fun WaitingBadge(count: Int, modifier: Modifier = Modifier) {
    if (count <= 0) return
    Surface(
        modifier = modifier,
        color = SgColors.Waiting,
        shape = RoundedCornerShape(50),
    ) {
        Text(
            text = count.toString(),
            color = Color(0xFF141414),
            fontWeight = FontWeight.Bold,
            fontSize = 11.sp,
            modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
        )
    }
}

@Composable
fun TagChip(text: String, color: Color = SgColors.TextSecondary, modifier: Modifier = Modifier) {
    Box(
        modifier = modifier
            .border(1.dp, color.copy(alpha = 0.5f), RoundedCornerShape(50))
            .padding(horizontal = 6.dp, vertical = 2.dp),
    ) {
        Text(
            text = text,
            color = color,
            style = MaterialTheme.typography.labelSmall,
            fontSize = 10.sp,
            maxLines = 1,
        )
    }
}

@Composable
fun MutedIcon(modifier: Modifier = Modifier) {
    Icon(
        imageVector = Icons.Default.NotificationsOff,
        contentDescription = "Muted",
        tint = SgColors.TextSecondary,
        modifier = modifier.size(14.dp),
    )
}

@Composable
fun MuteAllActionButton(
    mutedAll: Boolean,
    onToggle: () -> Unit,
) {
    IconButton(onClick = onToggle) {
        Icon(
            imageVector = if (mutedAll) Icons.Default.NotificationsOff else Icons.Default.Notifications,
            contentDescription = if (mutedAll) "Unmute all notifications" else "Mute all notifications",
            tint = if (mutedAll) SgColors.Waiting else SgColors.TextSecondary,
        )
    }
}

@Composable
fun MutedAllBanner(
    onUnmute: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Surface(
        modifier = modifier.fillMaxWidth(),
        color = SgColors.Waiting.copy(alpha = 0.10f),
        border = BorderStroke(1.dp, SgColors.Waiting.copy(alpha = 0.32f)),
        shape = RoundedCornerShape(12.dp),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(start = 12.dp, end = 6.dp, top = 4.dp, bottom = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Icon(
                imageVector = Icons.Default.NotificationsOff,
                contentDescription = null,
                tint = SgColors.Waiting,
                modifier = Modifier.size(16.dp),
            )
            Text(
                text = "All notifications muted",
                style = MaterialTheme.typography.bodySmall,
                color = SgColors.TextPrimary,
                modifier = Modifier.weight(1f),
            )
            TextButton(onClick = onUnmute) {
                Text("Unmute", color = SgColors.Waiting)
            }
        }
    }
}

@Composable
fun ConnectionBanner(
    status: ConnStatus,
    problem: String?,
    modifier: Modifier = Modifier,
) {
    if (status == ConnStatus.OPEN || status == ConnStatus.SIGNED_OUT) return
    Surface(
        modifier = modifier.fillMaxWidth(),
        color = SgColors.SurfaceElevated,
        tonalElevation = 2.dp,
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            CircularProgressIndicator(
                modifier = Modifier.size(16.dp),
                strokeWidth = 2.dp,
                color = SgColors.Accent,
            )
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = if (status == ConnStatus.CONNECTING) "Connecting…" else "Reconnecting…",
                    style = MaterialTheme.typography.titleSmall,
                )
                if (!problem.isNullOrBlank()) {
                    Text(
                        text = problem,
                        style = MaterialTheme.typography.bodySmall,
                        color = SgColors.TextSecondary,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}

@Composable
fun OutdatedLiteBanner(
    outdatedProducers: List<ProducerState>,
    onDismiss: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    if (outdatedProducers.isEmpty()) return
    val deviceNames = outdatedProducers
        .map { it.deviceName.ifBlank { "Mac" } }
        .distinct()
    val title = if (deviceNames.size == 1) {
        "Update SplitGrid Lite on ${deviceNames.first()}"
    } else {
        "Update SplitGrid Lite on ${deviceNames.size} Macs"
    }
    Surface(
        modifier = modifier.fillMaxWidth(),
        color = SgColors.Waiting.copy(alpha = 0.12f),
        border = BorderStroke(1.dp, SgColors.Waiting.copy(alpha = 0.4f)),
        shape = RoundedCornerShape(12.dp),
    ) {
        Row(
            modifier = Modifier.padding(12.dp),
            verticalAlignment = Alignment.Top,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Icon(
                imageVector = Icons.Default.Warning,
                contentDescription = null,
                tint = SgColors.Waiting,
                modifier = Modifier
                    .padding(top = 2.dp)
                    .size(18.dp),
            )
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = title,
                    style = MaterialTheme.typography.titleSmall,
                    color = SgColors.TextPrimary,
                )
                Text(
                    text = "Update and restart SplitGrid Lite on your Mac for full session sync and attachments.",
                    style = MaterialTheme.typography.bodySmall,
                    color = SgColors.TextSecondary,
                )
            }
            if (onDismiss != null) {
                IconButton(onClick = onDismiss, modifier = Modifier.size(28.dp)) {
                    Icon(
                        imageVector = Icons.Default.Close,
                        contentDescription = "Dismiss",
                        tint = SgColors.TextSecondary,
                        modifier = Modifier.size(16.dp),
                    )
                }
            }
        }
    }
}

@Composable
fun InlineStatusLine(
    text: String,
    isError: Boolean,
    onDismiss: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    Row(
        modifier = modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (isError) {
            Icon(
                imageVector = Icons.Default.Warning,
                contentDescription = null,
                tint = SgColors.Error,
                modifier = Modifier.size(16.dp),
            )
        } else {
            CircularProgressIndicator(
                modifier = Modifier.size(14.dp),
                strokeWidth = 2.dp,
                color = SgColors.Accent,
            )
        }
        Text(
            text = text,
            style = MaterialTheme.typography.bodySmall,
            color = if (isError) SgColors.Error else SgColors.TextSecondary,
            modifier = Modifier.weight(1f),
        )
        if (onDismiss != null) {
            IconButton(onClick = onDismiss, modifier = Modifier.size(24.dp)) {
                Icon(
                    imageVector = Icons.Default.Close,
                    contentDescription = "Dismiss",
                    tint = SgColors.TextSecondary,
                    modifier = Modifier.size(14.dp),
                )
            }
        }
    }
}

@Composable
fun EmptyStateView(
    title: String,
    description: String,
    loading: Boolean = false,
    modifier: Modifier = Modifier,
) {
    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(32.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        if (loading) {
            CircularProgressIndicator(color = SgColors.Accent)
            Spacer(modifier = Modifier.width(4.dp))
        }
        Text(
            text = title,
            style = MaterialTheme.typography.titleMedium,
            color = SgColors.TextPrimary,
        )
        Text(
            text = description,
            style = MaterialTheme.typography.bodySmall,
            color = SgColors.TextSecondary,
        )
    }
}

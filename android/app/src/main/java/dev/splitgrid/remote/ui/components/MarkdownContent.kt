package dev.splitgrid.remote.ui.components

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.ClickableText
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.splitgrid.remote.ui.theme.MonoFontFamily
import dev.splitgrid.remote.ui.theme.SgColors
import uniffi.sg_remote_core.MdBlock
import uniffi.sg_remote_core.MdInlineSpan
import uniffi.sg_remote_core.markdownBlocks
import uniffi.sg_remote_core.markdownInline

private const val LINK_TAG = "SG_URL"

/**
 * Converts `sg-remote-core` [MdInlineSpan] items (including Unicode LaTeX math!) into a styled
 * Jetpack Compose [AnnotatedString].
 */
fun buildMarkdownAnnotatedString(
    spans: List<MdInlineSpan>,
    linkColor: Color = SgColors.Accent,
    codeBg: Color = Color(0xFF282828),
): AnnotatedString = buildAnnotatedString {
    for (span in spans) {
        val start = length
        append(span.text)
        val end = length
        val decoration = when {
            span.strikethrough && span.link != null -> TextDecoration.combine(
                listOf(TextDecoration.LineThrough, TextDecoration.Underline),
            )
            span.strikethrough -> TextDecoration.LineThrough
            span.link != null -> TextDecoration.Underline
            else -> null
        }
        addStyle(
            SpanStyle(
                fontWeight = if (span.bold) FontWeight.Bold else null,
                fontStyle = if (span.italic) FontStyle.Italic else null,
                textDecoration = decoration,
                fontFamily = if (span.code) MonoFontFamily else null,
                background = if (span.code) codeBg else Color.Unspecified,
                color = if (span.link != null) linkColor else Color.Unspecified,
            ),
            start = start,
            end = end,
        )
        if (!span.link.isNullOrBlank()) {
            addStringAnnotation(tag = LINK_TAG, annotation = span.link!!, start = start, end = end)
        }
    }
}

/**
 * Renders Markdown (headings, paragraphs, lists, quotes, fenced code, GFM tables, Unicode LaTeX
 * display & inline math, rules, safe links) parsed by `sg-remote-core`.
 */
@Composable
fun MarkdownContent(
    text: String,
    modifier: Modifier = Modifier,
    textColor: Color = SgColors.TextPrimary,
) {
    val blocks = remember(text) { markdownBlocks(text) }
    SelectionContainer(modifier = modifier) {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            blocks.forEach { block ->
                MarkdownBlockView(block = block, textColor = textColor)
            }
        }
    }
}

@Suppress("DEPRECATION")
@Composable
private fun InlineMarkdownText(
    source: String,
    style: TextStyle,
    modifier: Modifier = Modifier,
) {
    val uriHandler = LocalUriHandler.current
    val annotated = remember(source) {
        buildMarkdownAnnotatedString(markdownInline(source))
    }
    ClickableText(
        text = annotated,
        style = style,
        modifier = modifier,
        onClick = { offset ->
            annotated.getStringAnnotations(tag = LINK_TAG, start = offset, end = offset)
                .firstOrNull()?.let { ann ->
                    runCatching { uriHandler.openUri(ann.item) }
                }
        },
    )
}

@Composable
private fun MarkdownBlockView(block: MdBlock, textColor: Color) {
    val clipboard = LocalClipboardManager.current
    when (block) {
        is MdBlock.Paragraph -> {
            InlineMarkdownText(
                source = block.text,
                style = MaterialTheme.typography.bodyMedium.copy(color = textColor),
            )
        }
        is MdBlock.Heading -> {
            val lvl = block.level.toInt()
            val style = when {
                lvl <= 1 -> MaterialTheme.typography.titleLarge
                lvl == 2 -> MaterialTheme.typography.titleMedium
                else -> MaterialTheme.typography.titleSmall
            }.copy(color = textColor, fontWeight = FontWeight.Bold)
            InlineMarkdownText(source = block.text, style = style)
        }
        is MdBlock.ListItem -> {
            val indentDp = (block.depth.toInt() * 14).dp
            Row(
                modifier = Modifier.padding(start = indentDp),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.Top,
            ) {
                Text(
                    text = block.marker,
                    style = MaterialTheme.typography.bodyMedium,
                    color = SgColors.TextSecondary,
                )
                InlineMarkdownText(
                    source = block.text,
                    style = MaterialTheme.typography.bodyMedium.copy(color = textColor),
                    modifier = Modifier.weight(1f),
                )
            }
        }
        is MdBlock.Quote -> {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Box(
                    modifier = Modifier
                        .width(3.dp)
                        .height(20.dp)
                        .background(SgColors.TextTertiary, RoundedCornerShape(2.dp)),
                )
                InlineMarkdownText(
                    source = block.text,
                    style = MaterialTheme.typography.bodyMedium.copy(color = SgColors.TextSecondary),
                    modifier = Modifier.weight(1f),
                )
            }
        }
        is MdBlock.Code -> {
            Surface(
                color = SgColors.SurfaceElevated,
                shape = RoundedCornerShape(8.dp),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .background(SgColors.SurfaceHighlight)
                            .padding(horizontal = 10.dp, vertical = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Text(
                            text = block.lang?.ifBlank { null } ?: "code",
                            style = MaterialTheme.typography.labelSmall,
                            fontFamily = MonoFontFamily,
                            color = SgColors.TextSecondary,
                        )
                        IconButton(
                            onClick = { clipboard.setText(AnnotatedString(block.text)) },
                            modifier = Modifier.height(24.dp).width(24.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Default.ContentCopy,
                                contentDescription = "Copy code",
                                tint = SgColors.TextSecondary,
                                modifier = Modifier.height(14.dp),
                            )
                        }
                    }
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .horizontalScroll(rememberScrollState())
                            .padding(10.dp),
                    ) {
                        Text(
                            text = block.text,
                            fontFamily = MonoFontFamily,
                            fontSize = 12.5.sp,
                            lineHeight = 18.sp,
                            color = SgColors.TextPrimary,
                        )
                    }
                }
            }
        }
        is MdBlock.Math -> {
            Surface(
                color = SgColors.SurfaceElevated,
                shape = RoundedCornerShape(8.dp),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState())
                        .padding(horizontal = 12.dp, vertical = 10.dp),
                ) {
                    Text(
                        text = block.rendered,
                        fontFamily = MonoFontFamily,
                        fontSize = 14.sp,
                        color = SgColors.TextPrimary,
                    )
                }
            }
        }
        is MdBlock.Table -> {
            Surface(
                color = SgColors.SurfaceElevated,
                shape = RoundedCornerShape(8.dp),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Row(
                    modifier = Modifier
                        .horizontalScroll(rememberScrollState())
                        .padding(10.dp),
                ) {
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        block.rows.forEachIndexed { rowIdx, cells ->
                            Row(horizontalArrangement = Arrangement.spacedBy(14.dp)) {
                                cells.forEach { cell ->
                                    val cellStyle = MaterialTheme.typography.bodySmall.copy(
                                        color = textColor,
                                        fontWeight = if (rowIdx == 0) FontWeight.SemiBold else FontWeight.Normal,
                                    )
                                    InlineMarkdownText(source = cell, style = cellStyle)
                                }
                            }
                            if (rowIdx == 0) {
                                HorizontalDivider(color = SgColors.Border)
                            }
                        }
                    }
                }
            }
        }
        MdBlock.Rule -> {
            HorizontalDivider(color = SgColors.Border, modifier = Modifier.padding(vertical = 4.dp))
        }
    }
}

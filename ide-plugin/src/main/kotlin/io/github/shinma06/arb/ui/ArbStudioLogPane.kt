package io.github.shinma06.arb.ui

import androidx.compose.foundation.VerticalScrollbar
import androidx.compose.foundation.background
import androidx.compose.foundation.defaultScrollbarStyle
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.foundation.hoverable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsHoveredAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollbarAdapter
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.PointerEventType
import androidx.compose.ui.input.pointer.PointerIcon
import androidx.compose.ui.input.pointer.isCtrlPressed
import androidx.compose.ui.input.pointer.isMetaPressed
import androidx.compose.ui.input.pointer.pointerHoverIcon
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupProperties
import io.github.shinma06.arb.ipc.HostOs
import io.github.shinma06.arb.state.ArbFormatters
import io.github.shinma06.arb.state.ExpandedLogPreview
import io.github.shinma06.arb.state.LogLayer
import io.github.shinma06.arb.state.LogSeverityFloor
import io.github.shinma06.arb.state.SourceCandidate
import io.github.shinma06.arb.state.SourceJumpParser
import io.github.shinma06.arb.state.SyncFollowMode
import io.github.shinma06.arb.state.SyncedEventKind
import io.github.shinma06.arb.state.SyncedEventRow
import io.github.shinma06.arb.state.rowKey
import io.github.shinma06.arb.state.shouldAutoScroll
import org.jetbrains.jewel.foundation.theme.JewelTheme
import org.jetbrains.jewel.ui.Orientation
import org.jetbrains.jewel.ui.component.Divider
import org.jetbrains.jewel.ui.component.Text
import org.jetbrains.jewel.ui.component.TextField
import org.jetbrains.jewel.ui.theme.scrollbarStyle
import java.awt.Cursor

private val EXPANDED_MESSAGE_MAX_HEIGHT = 168.dp
private val SCROLLBAR_GUTTER = 14.dp
private const val DOUBLE_CLICK_MS = 350L

/**
 * The 操作＆ログ tab: non-exclusive layer chips, search bar, hidden-hit notices and the list itself
 * (selected-row expansion, playhead pill, source-jump candidates).
 */
@Composable
internal fun StudioLogPane(
    controller: ArbStudioController,
    onSearchFocusChanged: (Boolean) -> Unit,
    modifier: Modifier = Modifier,
) {
    val searchFocusRequester = remember { FocusRequester() }
    LaunchedEffect(controller.searchFocusRequestId) {
        if (controller.searchFocusRequestId > 0L) runCatching { searchFocusRequester.requestFocus() }
    }
    // A selected row that disappears (layer off, filter) must not strand keyboard focus on a dead node.
    val selectedKey = controller.selectedRowKey
    val selectedIndex = controller.selectedRowIndex
    LaunchedEffect(selectedKey, selectedIndex) {
        if (selectedKey != null && selectedIndex == null) controller.requestRootFocus()
    }
    Column(modifier = modifier) {
        LayerChipRow(controller)
        LogSearchBar(controller, searchFocusRequester, onSearchFocusChanged)
        LogSearchNotices(controller)
        Divider(
            orientation = Orientation.Horizontal,
            modifier = Modifier.fillMaxWidth(),
            color = ArbJewelPalette.hairlineDivider(),
        )
        LogList(controller, Modifier.weight(1f).fillMaxWidth())
    }
}

// ---- Layer chips ------------------------------------------------------------------------------------

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun LayerChipRow(controller: ArbStudioController) {
    val counts = controller.layerCounts
    val visibility = controller.layerVisibility
    val apps = controller.targetAppOptions
    Row(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        FlowRow(
            modifier = Modifier.weight(1f),
            horizontalArrangement = Arrangement.spacedBy(4.dp),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            // The chip itself switches the layer ON/OFF; with several candidate apps a separate `▾` picks the target.
            ArbFilterTab(
                label = chipLabel("アプリ", counts.app, visibility.app),
                selected = visibility.app,
                onClick = { controller.toggleLayer(LogLayer.APP) },
            )
            if (apps.size > 1) {
                Box {
                    ArbFilterTab(
                        label = "▾",
                        selected = controller.appPopoverOpen,
                        onClick = { controller.appPopoverOpen = !controller.appPopoverOpen },
                        modifier = Modifier.semantics { contentDescription = "対象アプリを選択" },
                    )
                    if (controller.appPopoverOpen) AppPopover(controller, apps)
                }
            }
            ArbFilterTab(
                label = chipLabel("操作", counts.interaction, visibility.interaction),
                selected = visibility.interaction,
                onClick = { controller.toggleLayer(LogLayer.INTERACTION) },
            )
            ArbFilterTab(
                label = chipLabel("他アプリ", counts.otherApp, visibility.otherApp, checkMark = false),
                selected = visibility.otherApp,
                onClick = { controller.toggleLayer(LogLayer.OTHER_APP) },
            )
            ArbFilterTab(
                label = chipLabel("OS", counts.os, visibility.os, checkMark = false),
                selected = visibility.os,
                onClick = { controller.toggleLayer(LogLayer.OS) },
            )
        }
        controller.logLoadProgress?.let { progress ->
            Text(
                text = progress.label,
                style = ArbJewelPalette.bodyStyle(sizeSp = 10.5f, color = ArbJewelPalette.mutedText()),
                maxLines = 1,
                softWrap = false,
            )
        }
        Text(
            text = controller.shownOfTotalText,
            style = ArbJewelPalette.bodyStyle(sizeSp = 10.5f, color = ArbJewelPalette.mutedText()),
            maxLines = 1,
            softWrap = false,
        )
    }
}

private fun chipLabel(name: String, count: Int, on: Boolean, checkMark: Boolean = true): String {
    val prefix = if (on && checkMark) "● " else ""
    return "$prefix$name ${String.format(java.util.Locale.ROOT, "%,d", count)}"
}

@Composable
private fun AppPopover(controller: ArbStudioController, apps: List<TargetAppOption>) {
    Popup(
        alignment = Alignment.BottomStart,
        onDismissRequest = { controller.appPopoverOpen = false },
        properties = PopupProperties(focusable = false, dismissOnClickOutside = true),
    ) {
        val shape = RoundedCornerShape(8.dp)
        Column(
            modifier = Modifier
                .clip(shape)
                .background(ArbJewelPalette.panelBackground(), shape)
                .padding(4.dp)
                .semantics { contentDescription = "対象アプリの選択" },
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            ArbFilterTab(
                label = (if (controller.selectedTargetApp == null) "● " else "") + "自動選択に戻す",
                selected = controller.selectedTargetApp == null,
                onClick = {
                    controller.selectTargetApp(null)
                    controller.appPopoverOpen = false
                },
                modifier = Modifier.fillMaxWidth(),
            )
            for (option in apps) {
                ArbFilterTab(
                    label = (if (option.selected) "● " else "") + option.packageName,
                    selected = option.selected,
                    onClick = {
                        controller.selectTargetApp(option.packageName)
                        controller.appPopoverOpen = false
                    },
                )
            }
        }
    }
}

// ---- Search bar -------------------------------------------------------------------------------------

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun LogSearchBar(
    controller: ArbStudioController,
    searchFocusRequester: FocusRequester,
    onSearchFocusChanged: (Boolean) -> Unit,
) {
    val hostOs = remember { HostOs.detect() }
    val query = controller.logQuery
    Column(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 2.dp),
        verticalArrangement = Arrangement.spacedBy(3.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            TextField(
                state = controller.searchFieldState,
                placeholder = {
                    Text(
                        "検索 (${hostOs.primaryModifierLabel}+F)",
                        style = ArbJewelPalette.bodyStyle(11f, color = ArbJewelPalette.mutedText()),
                    )
                },
                modifier = Modifier
                    .weight(1f)
                    .focusRequester(searchFocusRequester)
                    .onFocusChanged { onSearchFocusChanged(it.hasFocus) }
                    .studioFocusZone(ZONE_SEARCH)
                    .semantics { contentDescription = "ログ検索" },
            )
            val status = controller.searchStatusText
            if (status.isNotEmpty()) {
                Text(
                    text = status,
                    style = ArbJewelPalette.tabularMonoStyle(sizeSp = 10.5f, color = ArbJewelPalette.mutedText()),
                    maxLines = 1,
                    softWrap = false,
                )
            }
            ArbSubtleAction(
                label = "",
                iconKey = ArbIcons.SearchPrevious.key,
                compact = true,
                enabled = controller.searchResult.hitCount > 0,
                tooltip = "前のヒット (Shift+Enter)",
                onClick = { controller.previousHit() },
                modifier = Modifier.semantics { contentDescription = "前のヒット" },
            )
            ArbSubtleAction(
                label = "",
                iconKey = ArbIcons.SearchNext.key,
                compact = true,
                enabled = controller.searchResult.hitCount > 0,
                tooltip = "次のヒット (Enter)",
                onClick = { controller.nextHit() },
                modifier = Modifier.semantics { contentDescription = "次のヒット" },
            )
        }
        FlowRow(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(3.dp),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            ArbFilterTab(label = "Aa", selected = query.caseSensitive, onClick = { controller.toggleCaseSensitive() })
            ArbFilterTab(label = ".*", selected = query.regex, onClick = { controller.toggleRegex() })
            ArbFilterTab(label = "ヒットのみ", selected = query.filterToHitsOnly, onClick = { controller.toggleHitsOnly() })
            ArbSpacerH(width = 6.dp)
            for (level in LogSeverityFloor.entries) {
                ArbFilterTab(
                    label = level.letter,
                    selected = query.minLevel == level,
                    onClick = { controller.selectMinLevel(level) },
                    modifier = Modifier.semantics { contentDescription = "最小レベル ${level.letter}" },
                )
            }
            ArbSpacerH(width = 6.dp)
            val errors = controller.errorCount
            Text(
                text = "エラー $errors",
                style = ArbJewelPalette.bodyStyle(
                    sizeSp = 11f,
                    color = if (errors > 0) ArbJewelPalette.recRed() else ArbJewelPalette.mutedText(),
                ),
                modifier = Modifier.padding(horizontal = 4.dp, vertical = 5.dp),
                maxLines = 1,
                softWrap = false,
            )
            ArbSubtleAction(
                label = "",
                iconKey = ArbIcons.SearchPrevious.key,
                compact = true,
                enabled = errors > 0,
                tooltip = "前のエラー",
                onClick = { controller.previousError() },
                modifier = Modifier.semantics { contentDescription = "前のエラー" },
            )
            ArbSubtleAction(
                label = "",
                iconKey = ArbIcons.SearchNext.key,
                compact = true,
                enabled = errors > 0,
                tooltip = "次のエラー",
                onClick = { controller.nextError() },
                modifier = Modifier.semantics { contentDescription = "次のエラー" },
            )
        }
        controller.searchResult.regexError?.let { message ->
            Text(
                text = message,
                style = ArbJewelPalette.bodyStyle(sizeSp = 10.5f, color = ArbJewelPalette.recRed()),
                modifier = Modifier.semantics { contentDescription = "正規表現エラー" },
            )
        }
    }
}

@Composable
private fun LogSearchNotices(controller: ArbStudioController) {
    for (notice in controller.searchNotices) {
        ArbSoftBanner(
            background = ArbJewelPalette.warningAmberSoft(),
            accent = ArbJewelPalette.warningAmber(),
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
        ) {
            Text(
                text = notice.text,
                style = ArbJewelPalette.bodyStyle(sizeSp = 11f, color = ArbJewelPalette.primaryText()),
                modifier = Modifier.weight(1f),
            )
            ArbSubtleAction(
                label = notice.actionLabel,
                compact = true,
                onClick = { controller.applySearchNotice(notice) },
            )
        }
    }
}

// ---- The list ---------------------------------------------------------------------------------------

private fun distinctListKeys(rows: List<SyncedEventRow>): Array<String> {
    val seen = HashMap<String, Int>(rows.size * 2)
    return Array(rows.size) { i ->
        val base = rows[i].rowKey
        val n = seen.merge(base, 1, Int::plus) ?: 1
        if (n == 1) base else "$base~$n"
    }
}

private fun LazyListState.snapshot(): LogViewportSnapshot? {
    val items = layoutInfo.visibleItemsInfo
    if (items.isEmpty()) return null
    return LogViewportSnapshot(
        firstVisibleIndex = items.first().index,
        lastVisibleIndex = items.last().index,
        itemOffsets = items.map { it.index to it.offset },
    )
}

@Composable
private fun LogList(controller: ArbStudioController, modifier: Modifier) {
    val rows = controller.syncedRows
    // Held outside the empty branch: hiding every layer and showing one again must not lose the scroll position.
    val listState = rememberLazyListState()
    if (rows.isEmpty()) {
        Box(modifier.padding(16.dp), contentAlignment = Alignment.Center) {
            Text(
                text = "該当する操作・ログがありません",
                style = ArbJewelPalette.bodyStyle(11.5f, color = ArbJewelPalette.mutedText()),
            )
        }
        return
    }
    val keys = remember(rows) { distinctListKeys(rows) }
    val density = LocalDensity.current
    val gutterPx = with(density) { SCROLLBAR_GUTTER.toPx() }

    DisposableEffect(listState) {
        controller.logViewportProbe = { listState.snapshot() }
        onDispose { controller.logViewportProbe = null }
    }

    // The playhead row is derived from video time; the asymmetric follow state decides whether it may pull the list.
    val playheadIndex = controller.playheadRowIndex
    LaunchedEffect(playheadIndex, controller.isPlaying) { controller.observePlayheadRow(playheadIndex) }
    val follow = controller.followState
    LaunchedEffect(follow.playheadRowIndex, follow.mayAutoScrollOnTick, rows) {
        val target = follow.playheadRowIndex ?: return@LaunchedEffect
        if (target !in rows.indices) return@LaunchedEffect
        val visible = listState.layoutInfo.visibleItemsInfo.any { it.index == target }
        if (shouldAutoScroll(follow, visible)) {
            listState.animateScrollToItem(target, scrollOffset = -(listState.layoutInfo.viewportSize.height / 3))
        }
    }

    val request = controller.logScrollRequest
    LaunchedEffect(request?.id) {
        val r = request ?: return@LaunchedEffect
        if (r.rowIndex in rows.indices) {
            val viewport = listState.layoutInfo.viewportSize.height
            when (r.mode) {
                LogScrollRequest.Mode.RESTORE_OFFSET -> listState.scrollToItem(r.rowIndex, scrollOffset = -r.offsetPx)
                LogScrollRequest.Mode.TOP_THIRD -> listState.animateScrollToItem(r.rowIndex, scrollOffset = -(viewport / 3))
                LogScrollRequest.Mode.CENTER -> listState.scrollToItem(r.rowIndex, scrollOffset = -(viewport / 2 - 24))
                LogScrollRequest.Mode.ENSURE_VISIBLE -> {
                    val info = listState.layoutInfo
                    val item = info.visibleItemsInfo.firstOrNull { it.index == r.rowIndex }
                    when {
                        item == null -> listState.scrollToItem(r.rowIndex, scrollOffset = -(viewport / 2 - 24))
                        item.offset < 0 -> listState.scrollBy(item.offset.toFloat())
                        item.offset + item.size > info.viewportEndOffset ->
                            listState.scrollBy((item.offset + item.size - info.viewportEndOffset).toFloat())
                    }
                }
            }
        }
        controller.consumeLogScrollRequest(r.id)
    }

    Box(
        modifier = modifier
            // Wheel / trackpad / scrollbar drags are the only things that detach the list from the playhead.
            .pointerInput(gutterPx) {
                awaitPointerEventScope {
                    while (true) {
                        val event = awaitPointerEvent(androidx.compose.ui.input.pointer.PointerEventPass.Initial)
                        when (event.type) {
                            PointerEventType.Scroll -> controller.onUserScrolledLog()
                            PointerEventType.Press ->
                                if (event.changes.firstOrNull()?.position?.x?.let { it > size.width - gutterPx } == true) {
                                    controller.onUserScrolledLog()
                                }
                            else -> Unit
                        }
                    }
                }
            },
    ) {
        val jewelSb = JewelTheme.scrollbarStyle
        val hostOs = remember { HostOs.detect() }
        LazyColumn(
            state = listState,
            modifier = Modifier.fillMaxSize().padding(start = 4.dp, end = 4.dp, top = 2.dp, bottom = 2.dp),
            verticalArrangement = Arrangement.spacedBy(1.dp),
        ) {
            items(rows.size, key = { keys[it] }) { index ->
                val row = rows[index]
                LogEventRow(
                    controller = controller,
                    row = row,
                    index = index,
                    selected = row.rowKey == controller.selectedRowKey,
                    isPlayhead = index == playheadIndex,
                    primaryIsCommand = hostOs.usesCommandAsPrimaryModifier,
                )
            }
        }
        VerticalScrollbar(
            adapter = rememberScrollbarAdapter(listState),
            modifier = Modifier.align(Alignment.CenterEnd).fillMaxHeight(),
            style = defaultScrollbarStyle().copy(
                thickness = jewelSb.scrollbarVisibility.trackThickness,
                shape = RoundedCornerShape(jewelSb.metrics.thumbCornerSize),
                unhoverColor = jewelSb.colors.thumbOpaqueBackground.copy(alpha = 0.45f),
                hoverColor = jewelSb.colors.thumbBackgroundActive,
            ),
        )
        ReturnToPlayheadPill(controller, listState, Modifier.align(Alignment.BottomCenter))
        controller.sourceJumpNotice?.let { notice ->
            ArbSoftBanner(
                background = ArbJewelPalette.accentSoft(),
                accent = ArbJewelPalette.accent(),
                modifier = Modifier.align(Alignment.TopCenter).padding(8.dp),
            ) {
                Text(notice, style = ArbJewelPalette.bodyStyle(sizeSp = 11f), modifier = Modifier.weight(1f))
            }
        }
        controller.sourceChoices?.let { choices ->
            SourceCandidatePopover(controller, choices, Modifier.align(Alignment.Center))
        }
    }
}

private fun formatClock(ns: Long): String {
    val totalMs = (ns / 1_000_000L).coerceAtLeast(0L)
    val minutes = totalMs / 60_000L
    val seconds = (totalMs / 1_000L) % 60L
    val millis = totalMs % 1_000L
    return String.format(java.util.Locale.ROOT, "%02d:%02d.%03d", minutes, seconds, millis)
}

@Composable
private fun ReturnToPlayheadPill(controller: ArbStudioController, listState: LazyListState, modifier: Modifier) {
    val follow = controller.followState
    val target = controller.playheadRowIndex
    if (follow.mode != SyncFollowMode.DETACHED_READING || target == null) return
    val info = listState.layoutInfo.visibleItemsInfo
    val arrow = when {
        info.isEmpty() -> ""
        target < info.first().index -> "↑ "
        target > info.last().index -> "↓ "
        else -> ""
    }
    ArbSemanticPill(
        label = "${arrow}現在時刻へ (${formatClock(controller.playheadTimeNs)})",
        background = ArbJewelPalette.accent(),
        foreground = ArbJewelPalette.panelBackground(),
        modifier = modifier.padding(bottom = 10.dp).semantics { contentDescription = "現在時刻へ戻る" },
        tooltip = "再生位置のログへ戻り、自動追従を再開します",
        onClick = { controller.returnToPlayhead() },
    )
}

// ---- Source candidates -----------------------------------------------------------------------------

@Composable
private fun SourceCandidatePopover(
    controller: ArbStudioController,
    choices: List<SourceCandidate>,
    modifier: Modifier,
) {
    val shape = RoundedCornerShape(8.dp)
    Column(
        modifier = modifier
            .padding(12.dp)
            .studioFocusZone(ZONE_SOURCE_CHOICES)
            .clip(shape)
            .background(ArbJewelPalette.panelBackground(), shape)
            .padding(6.dp)
            .semantics { contentDescription = "ソースの候補" },
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        Text(
            text = "候補が複数あります (↑↓ で選択 / Enter で開く / Esc で閉じる)",
            style = ArbJewelPalette.bodyStyle(sizeSp = 10.5f, color = ArbJewelPalette.mutedText()),
            modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
        )
        choices.forEachIndexed { index, candidate ->
            val selected = index == controller.sourceChoiceIndex
            val label = buildString {
                append(candidate.fileName)
                candidate.lineNumber?.let { append(':').append(it) }
                candidate.declaredPackage?.let { append("  ").append(it) }
            }
            ArbFilterTab(
                label = label,
                selected = selected,
                onClick = { controller.chooseSourceCandidate(index) },
                modifier = Modifier.fillMaxWidth(),
            )
            if (selected && !candidate.lineText.isNullOrBlank()) {
                Text(
                    text = candidate.lineText!!.trim(),
                    style = ArbJewelPalette.tabularMonoStyle(sizeSp = 10f, color = ArbJewelPalette.mutedText()),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(start = 10.dp, end = 6.dp),
                )
            }
        }
    }
}

// ---- One row ----------------------------------------------------------------------------------------

private fun highlighted(text: String, controller: ArbStudioController, color: Color): AnnotatedString {
    val compiled = controller.compiledQuery
    if (!compiled.isActive || text.isEmpty()) return AnnotatedString(text)
    val ranges = compiled.matchRanges(text)
    if (ranges.isEmpty()) return AnnotatedString(text)
    return buildAnnotatedString {
        var cursor = 0
        for (range in ranges) {
            if (range.first < cursor || range.last >= text.length) continue
            append(text.substring(cursor, range.first))
            withStyle(SpanStyle(background = color)) { append(text.substring(range.first, range.last + 1)) }
            cursor = range.last + 1
        }
        append(text.substring(cursor))
    }
}

@Composable
private fun LogEventRow(
    controller: ArbStudioController,
    row: SyncedEventRow,
    index: Int,
    selected: Boolean,
    isPlayhead: Boolean,
    primaryIsCommand: Boolean,
) {
    val interactionSource = remember { MutableInteractionSource() }
    val hovered by interactionSource.collectIsHoveredAsState()
    val isCorrelatedLog = row.kind == SyncedEventKind.LOG && row.correlatedTapIndex != null
    val inTrim = controller.isRowInTrimRange(row)
    val osLayer = row.layer == LogLayer.OS
    val dimmed = !inTrim || osLayer
    val stripeColor = when {
        isPlayhead -> ArbJewelPalette.accent()
        row.kind == SyncedEventKind.CRASH -> ArbJewelPalette.recRed()
        isCorrelatedLog && inTrim -> ArbJewelPalette.infoCyan()
        inTrim -> ArbJewelPalette.accent()
        else -> Color.Transparent
    }
    val rowBg = when {
        selected -> ArbJewelPalette.accentSoft()
        isPlayhead -> ArbJewelPalette.accentSoft().copy(alpha = 0.5f)
        hovered -> ArbJewelPalette.subtleHoverFill()
        isCorrelatedLog && inTrim -> ArbJewelPalette.infoCyanSoft().copy(alpha = 0.45f)
        else -> Color.Transparent
    }
    val primaryColor = if (dimmed) ArbJewelPalette.dimmedText() else ArbJewelPalette.primaryText()
    val secondaryColor = if (dimmed) ArbJewelPalette.dimmedText() else ArbJewelPalette.mutedText()
    val hitColor = if (controller.navigationCursor == index) {
        ArbJewelPalette.warningAmber().copy(alpha = 0.55f)
    } else {
        ArbJewelPalette.warningAmber().copy(alpha = 0.28f)
    }
    val shape = RoundedCornerShape(5.dp)
    val lastTapUp = remember { longArrayOf(0L) }
    val canJump = remember(row) { controller.sourceRequestFor(row) != null }

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clip(shape)
            .background(rowBg, shape)
            .semantics {
                contentDescription = "ログ行 ${row.title} ${row.detail.lineSequence().firstOrNull().orEmpty()}"
            },
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .hoverable(interactionSource)
                // No `clickable`: a row must never take keyboard focus away from the Studio root, or
                // the next Space would re-click it instead of toggling playback.
                .pointerInput(row.rowKey, primaryIsCommand, canJump) {
                    awaitEachGesture {
                        val down = awaitFirstDown(requireUnconsumed = false)
                        val modifiers = currentEvent.keyboardModifiers
                        val primary = if (primaryIsCommand) modifiers.isMetaPressed else modifiers.isCtrlPressed
                        val up = waitForUpOrCancellation()
                        if (up != null) {
                            val doubleClick = down.uptimeMillis - lastTapUp[0] in 1..DOUBLE_CLICK_MS
                            lastTapUp[0] = if (doubleClick) 0L else up.uptimeMillis
                            controller.selectLogRow(row)
                            if ((primary || doubleClick) && canJump) controller.jumpToSourceForRow(row)
                        }
                    }
                }
                .padding(start = if (isCorrelatedLog) 10.dp else 4.dp, end = 6.dp, top = 4.dp, bottom = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Box(
                Modifier
                    .width(if (isPlayhead) 3.5.dp else 2.5.dp)
                    .height(24.dp)
                    .clip(RoundedCornerShape(2.dp))
                    .background(stripeColor),
            )
            Text(
                text = row.mediaTimeNs?.div(1_000_000L)?.let(ArbFormatters::formatTimecode) ?: "未同期",
                style = ArbJewelPalette.tabularMonoStyle(sizeSp = 10f, color = secondaryColor),
                maxLines = 1,
                softWrap = false,
            )
            LevelBadge(row, dimmed, secondaryColor)
            if (isCorrelatedLog) {
                ArbSemanticPill(
                    label = "Tap #${row.correlatedTapIndex}",
                    background = ArbJewelPalette.infoCyanSoft(),
                    foreground = if (dimmed) ArbJewelPalette.dimmedText() else ArbJewelPalette.infoCyan(),
                )
            }
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = highlighted(row.title, controller, hitColor),
                    style = ArbJewelPalette.bodyStyle(sizeSp = 11.5f, bold = row.kind != SyncedEventKind.LOG, color = primaryColor),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (row.detail.isNotBlank() && !selected) {
                    Text(
                        text = highlighted(row.detail, controller, hitColor),
                        style = ArbJewelPalette.tabularMonoStyle(sizeSp = 10.5f, color = secondaryColor),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            if (canJump && !selected) {
                JumpChip(controller, row)
            }
        }
        if (selected) {
            ExpandedRowBody(controller, row, canJump, hitColor, primaryColor)
        }
    }
}

@Composable
private fun LevelBadge(row: SyncedEventRow, dimmed: Boolean, secondaryColor: Color) {
    val (text, bg, fg) = when (row.kind) {
        SyncedEventKind.TAP -> Triple("TAP", ArbJewelPalette.infoCyanSoft(), ArbJewelPalette.infoCyan())
        SyncedEventKind.CRASH -> Triple("CRASH", ArbJewelPalette.recRedSoft(), ArbJewelPalette.recRed())
        SyncedEventKind.SCREEN_TRANSITION -> Triple("SCR", ArbJewelPalette.accentSoft(), ArbJewelPalette.accent())
        SyncedEventKind.LOG -> {
            val level = row.level?.uppercase()
            when (level) {
                "E", "F" -> Triple(level, ArbJewelPalette.recRedSoft(), ArbJewelPalette.recRed())
                "W" -> Triple("W", ArbJewelPalette.warningAmberSoft(), ArbJewelPalette.warningAmber())
                else -> Triple(level ?: "I", ArbJewelPalette.subtleTrackFill(), secondaryColor)
            }
        }
    }
    ArbSemanticPill(label = text, background = bg, foreground = if (dimmed) ArbJewelPalette.dimmedText() else fg)
}

@Composable
private fun JumpChip(controller: ArbStudioController, row: SyncedEventRow) {
    val label = controller.sourceJumpTargetOf(row)?.displayLabel ?: "ソース"
    val modifierLabel = remember { HostOs.detect().primaryModifierLabel }
    ArbSemanticPill(
        label = label,
        background = ArbJewelPalette.accentSoft(),
        foreground = ArbJewelPalette.accent(),
        tooltip = "ソースへ移動 ($modifierLabel+クリック / ダブルクリック / Enter)",
        modifier = Modifier.pointerHoverIcon(PointerIcon(Cursor.getPredefinedCursor(Cursor.HAND_CURSOR))),
        onClick = { controller.jumpToSourceForRow(row) },
    )
}

@Composable
private fun ExpandedRowBody(
    controller: ArbStudioController,
    row: SyncedEventRow,
    canJump: Boolean,
    hitColor: Color,
    primaryColor: Color,
) {
    val meta = remember(row) { rowMetaLine(row) }
    Column(
        modifier = Modifier.fillMaxWidth().padding(start = 12.dp, end = 8.dp, bottom = 6.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        if (meta.isNotEmpty()) {
            Text(
                text = meta,
                style = ArbJewelPalette.tabularMonoStyle(sizeSp = 10f, color = ArbJewelPalette.mutedText()),
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
        }
        if (row.detail.isNotBlank()) {
            // Only the head of a huge message is composed (a 256 KiB line or a 20,000-line trace would freeze
            // the UI thread); "コピー" below always carries the complete message.
            val preview = remember(row.detail) { ExpandedLogPreview.of(row.detail) }
            SelectionContainer(modifier = Modifier.studioFocusZone(ZONE_EXPANDED_TEXT)) {
                ArbScrollableColumn(modifier = Modifier.fillMaxWidth().heightIn(max = EXPANDED_MESSAGE_MAX_HEIGHT)) {
                    for (line in preview.lines) {
                        ExpandedMessageLine(controller, line, hitColor, primaryColor)
                    }
                    if (preview.truncated) {
                        Text(
                            text = preview.notice,
                            style = ArbJewelPalette.bodyStyle(sizeSp = 10.5f, color = ArbJewelPalette.mutedText()),
                            modifier = Modifier.semantics { contentDescription = "展開表示の省略" },
                        )
                    }
                }
            }
        }
        Row(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) {
            ArbSubtleAction(
                label = "ソースへ移動",
                iconKey = ArbIcons.JumpToSource.key,
                compact = true,
                enabled = canJump,
                tooltip = "該当ソースを開く (${HostOs.detect().primaryModifierLabel}+クリック / ダブルクリック / Enter)",
                onClick = { controller.jumpToSourceForRow(row) },
            )
            ArbSubtleAction(
                label = "コピー",
                iconKey = ArbIcons.CopyLog.key,
                compact = true,
                tooltip = "このログ行をコピー",
                onClick = { controller.copyRowText(row) },
            )
            if (row.frameIndex != null) {
                ArbSubtleAction(
                    label = "[In]",
                    compact = true,
                    tooltip = "このイベントを開始点 (In) に設定",
                    onClick = { row.frameIndex?.let { controller.applyInFrame(it, settled = true) } },
                )
                ArbSubtleAction(
                    label = "[Out]",
                    compact = true,
                    tooltip = "このイベントを終了点 (Out) に設定",
                    onClick = { row.frameIndex?.let { controller.applyOutFrame(it, settled = true) } },
                )
            }
        }
    }
}

private fun rowMetaLine(row: SyncedEventRow): String {
    val parts = ArrayList<String>(5)
    if (row.pid != null || row.tid != null) parts += "pid ${row.pid ?: "-"} / tid ${row.tid ?: "-"}"
    row.packageName?.takeIf { it.isNotBlank() }?.let { parts += it }
    row.level?.takeIf { it.isNotBlank() }?.let { parts += it }
    row.timestampUtc?.takeIf { it.isNotBlank() }?.let { parts += it.replace('T', ' ').removeSuffix("Z") }
    return parts.joinToString(" · ")
}

/** One line of an expanded message; a stack frame is a link that opens its source. */
@Composable
private fun ExpandedMessageLine(
    controller: ArbStudioController,
    line: String,
    hitColor: Color,
    primaryColor: Color,
) {
    val frame = remember(line) { SourceJumpParser.parseAllStackFrames(line).firstOrNull() }
    val style = ArbJewelPalette.tabularMonoStyle(sizeSp = 10.5f, color = primaryColor)
    if (frame == null) {
        val compiled = controller.compiledQuery
        val text = remember(line, compiled, hitColor) { highlighted(line, controller, hitColor) }
        Text(text = text, style = style)
        return
    }
    val interactionSource = remember { MutableInteractionSource() }
    val hovered by interactionSource.collectIsHoveredAsState()
    val text = remember(line, hovered, controller.compiledQuery) {
        buildAnnotatedString {
            val base = highlighted(line, controller, hitColor)
            append(base)
            val start = frame.startOffset.coerceIn(0, line.length)
            val end = (frame.endOffset + 1).coerceIn(start, line.length)
            addStyle(
                SpanStyle(
                    color = Color.Unspecified,
                    textDecoration = if (hovered) TextDecoration.Underline else TextDecoration.None,
                ),
                start,
                end,
            )
        }
    }
    ArbTooltip("ソースへ移動 (${frame.target.displayLabel})") {
        Text(
            text = text,
            style = style.copy(color = if (hovered) ArbJewelPalette.accent() else primaryColor),
            modifier = Modifier
                .hoverable(interactionSource)
                .pointerHoverIcon(PointerIcon(Cursor.getPredefinedCursor(Cursor.HAND_CURSOR)))
                .pointerInput(frame) { detectTapGestures(onTap = { controller.jumpToSource(frame.target) }) }
                .semantics { contentDescription = "スタックフレーム ${frame.target.displayLabel}" },
        )
    }
}

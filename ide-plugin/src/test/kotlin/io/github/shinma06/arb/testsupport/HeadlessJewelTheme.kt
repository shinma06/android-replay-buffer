@file:Suppress("INVISIBLE_REFERENCE", "INVISIBLE_MEMBER") // Read the bundled IDE component styles for headless rendering.

package io.github.shinma06.arb.testsupport

import androidx.compose.foundation.shape.CornerSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import org.jetbrains.jewel.bridge.icon.BridgeNewUiChecker
import org.jetbrains.jewel.bridge.theme.readCheckboxStyle
import org.jetbrains.jewel.bridge.theme.readDividerStyle
import org.jetbrains.jewel.bridge.theme.readScrollbarStyle
import org.jetbrains.jewel.bridge.theme.readTextFieldStyle
import org.jetbrains.jewel.bridge.theme.readTooltipStyle
import org.jetbrains.jewel.foundation.BorderColors
import org.jetbrains.jewel.foundation.GlobalColors
import org.jetbrains.jewel.foundation.GlobalMetrics
import org.jetbrains.jewel.foundation.LocalGlobalColors
import org.jetbrains.jewel.foundation.LocalGlobalMetrics
import org.jetbrains.jewel.foundation.OutlineColors
import org.jetbrains.jewel.foundation.TextColors
import org.jetbrains.jewel.foundation.theme.LocalContentColor
import org.jetbrains.jewel.foundation.theme.LocalTextStyle
import org.jetbrains.jewel.foundation.theme.OverrideDarkMode
import org.jetbrains.jewel.ui.component.styling.CheckboxIcons
import org.jetbrains.jewel.ui.component.styling.CheckboxMetrics
import org.jetbrains.jewel.ui.component.styling.CheckboxStyle
import org.jetbrains.jewel.ui.component.styling.LocalCheckboxStyle
import org.jetbrains.jewel.ui.component.styling.LocalDividerStyle
import org.jetbrains.jewel.ui.component.styling.LocalScrollbarStyle
import org.jetbrains.jewel.ui.component.styling.LocalTextFieldStyle
import org.jetbrains.jewel.ui.component.styling.LocalTooltipStyle
import org.jetbrains.jewel.ui.icon.LocalNewUiChecker
import org.jetbrains.jewel.ui.icon.PathIconKey
import org.jetbrains.jewel.ui.painter.CommonPainterHintsProvider
import org.jetbrains.jewel.ui.painter.LocalPainterHintsProvider
import org.jetbrains.jewel.ui.platform.LocalPlatformCursorController
import org.jetbrains.jewel.ui.platform.PlatformCursorController

/**
 * The styles the Studio's Jewel components read, taken from the bundled IDE so a headless
 * `ImageComposeScene` can render the real composables (no `Application` is needed for these).
 */
@Composable
fun HeadlessJewelTheme(content: @Composable () -> Unit) {
    val ink = Color.Black
    val colors = GlobalColors(
        BorderColors(ink, ink, ink), OutlineColors(ink, ink, ink, ink, ink),
        TextColors(ink, ink, ink, ink, ink, ink, ink), Color.White, Color.White,
    )
    val corners = CornerSize(3.dp)
    val normal = DpSize(16.dp, 16.dp)
    val selected = DpSize(20.dp, 20.dp)
    val checkbox = CheckboxStyle(
        readCheckboxStyle().colors,
        CheckboxMetrics(DpSize(24.dp, 24.dp), corners, corners, corners, corners, normal, normal, selected, selected, 4.dp),
        CheckboxIcons(PathIconKey("themes/expUI/icons/dark/checkBox.svg", CheckboxIcons::class.java)),
    )
    CompositionLocalProvider(
        LocalGlobalColors provides colors,
        LocalGlobalMetrics provides GlobalMetrics(1.dp, 24.dp),
        LocalNewUiChecker provides BridgeNewUiChecker,
        LocalContentColor provides ink,
        LocalTextStyle provides TextStyle(fontSize = 12.sp, lineHeight = 16.sp),
        LocalCheckboxStyle provides checkbox,
        LocalTextFieldStyle provides readTextFieldStyle(),
        LocalDividerStyle provides readDividerStyle(),
        LocalScrollbarStyle provides readScrollbarStyle(isDark = false),
        LocalTooltipStyle provides readTooltipStyle(),
        LocalPainterHintsProvider provides CommonPainterHintsProvider,
        LocalPlatformCursorController provides object : PlatformCursorController {
            override fun hideCursor() = Unit
        },
    ) {
        OverrideDarkMode(false) { content() }
    }
}

package io.github.shinma06.arb.ipc

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class HostOsShortcutModifierTest {
    @Test
    fun onlyMacUsesCommandAsThePrimaryShortcutModifier() {
        assertTrue(HostOs.detect("Mac OS X").usesCommandAsPrimaryModifier)
        assertTrue(HostOs.detect("Darwin").usesCommandAsPrimaryModifier)
        assertFalse(HostOs.detect("Windows 11").usesCommandAsPrimaryModifier)
        assertFalse(HostOs.detect("Linux").usesCommandAsPrimaryModifier)
    }

    @Test
    fun theTooltipLabelFollowsThePrimaryModifier() {
        assertEquals("Cmd", HostOs.detect("Mac OS X").primaryModifierLabel)
        assertEquals("Ctrl", HostOs.detect("Windows 11").primaryModifierLabel)
        assertEquals("Ctrl", HostOs.detect("Linux").primaryModifierLabel)
    }
}

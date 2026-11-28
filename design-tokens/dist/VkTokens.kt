// Generated from design-tokens/tokens.json by scripts/build.mjs. Do not edit by hand.
package com.vahikosha.design

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

data class VkColors(
    val primary: Color,
    val primaryHover: Color,
    val primaryStrong: Color,
    val onPrimary: Color,
    val accent: Color,
    val accentText: Color,
    val canvas: Color,
    val background: Color,
    val surface: Color,
    val surfaceElevated: Color,
    val surfaceSunken: Color,
    val border: Color,
    val borderStrong: Color,
    val text: Color,
    val textMuted: Color,
    val textDisabled: Color,
    val success: Color,
    val successSurface: Color,
    val warning: Color,
    val warningSurface: Color,
    val danger: Color,
    val dangerSurface: Color,
    val info: Color,
    val infoSurface: Color,
    val focus: Color,
    val selected: Color,
    val sidebar: Color,
    val onSidebar: Color,
    val sidebarActive: Color,
)

object VkTokens {
    val Light = VkColors(
        primary = Color(0xFF24458F),
        primaryHover = Color(0xFF1D3A7A),
        primaryStrong = Color(0xFF14234B),
        onPrimary = Color(0xFFFFFFFF),
        accent = Color(0xFFE9A51A),
        accentText = Color(0xFF8A5A00),
        canvas = Color(0xFFFFF5DF),
        background = Color(0xFFF7F8FA),
        surface = Color(0xFFFFFFFF),
        surfaceElevated = Color(0xFFFFFFFF),
        surfaceSunken = Color(0xFFEEF1F5),
        border = Color(0xFFDCE2EC),
        borderStrong = Color(0xFFB4BDCC),
        text = Color(0xFF172033),
        textMuted = Color(0xFF64708A),
        textDisabled = Color(0xFF9AA4B8),
        success = Color(0xFF067647),
        successSurface = Color(0xFFE7F6EE),
        warning = Color(0xFFB54708),
        warningSurface = Color(0xFFFEF3E2),
        danger = Color(0xFFC43D3D),
        dangerSurface = Color(0xFFFDECEC),
        info = Color(0xFF2766B2),
        infoSurface = Color(0xFFE8F0FA),
        focus = Color(0xFF24458F),
        selected = Color(0xFFE6ECF7),
        sidebar = Color(0xFF14234B),
        onSidebar = Color(0xFFE6EAF2),
        sidebarActive = Color(0xFFE9A51A),
    )

    val Dark = VkColors(
        primary = Color(0xFF8FAAE6),
        primaryHover = Color(0xFFA8BDEC),
        primaryStrong = Color(0xFFC9D6F3),
        onPrimary = Color(0xFF0B1430),
        accent = Color(0xFFE9A51A),
        accentText = Color(0xFFF2C25C),
        canvas = Color(0xFF1A2238),
        background = Color(0xFF0E1424),
        surface = Color(0xFF161E33),
        surfaceElevated = Color(0xFF1E2740),
        surfaceSunken = Color(0xFF0B1020),
        border = Color(0xFF2C3754),
        borderStrong = Color(0xFF46536F),
        text = Color(0xFFE8ECF4),
        textMuted = Color(0xFFA3ADC2),
        textDisabled = Color(0xFF5F6A82),
        success = Color(0xFF4CC38A),
        successSurface = Color(0xFF0F2E22),
        warning = Color(0xFFF5A15A),
        warningSurface = Color(0xFF33220F),
        danger = Color(0xFFF28B8B),
        dangerSurface = Color(0xFF3A1717),
        info = Color(0xFF7FB0EE),
        infoSurface = Color(0xFF132840),
        focus = Color(0xFF8FAAE6),
        selected = Color(0xFF22305A),
        sidebar = Color(0xFF0B1020),
        onSidebar = Color(0xFFC9D1E2),
        sidebarActive = Color(0xFFE9A51A),
    )

}

object VkType {
    val display = TextStyle(fontSize = 28.sp, lineHeight = 34.sp, fontWeight = FontWeight(600), fontFeatureSettings = "tnum")
    val pageTitle = TextStyle(fontSize = 22.sp, lineHeight = 28.sp, fontWeight = FontWeight(600), fontFeatureSettings = "tnum")
    val sectionTitle = TextStyle(fontSize = 18.sp, lineHeight = 24.sp, fontWeight = FontWeight(600), fontFeatureSettings = "tnum")
    val subsection = TextStyle(fontSize = 16.sp, lineHeight = 22.sp, fontWeight = FontWeight(600), fontFeatureSettings = "tnum")
    val body = TextStyle(fontSize = 16.sp, lineHeight = 24.sp, fontWeight = FontWeight(400), fontFeatureSettings = "tnum")
    val bodySmall = TextStyle(fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight(400), fontFeatureSettings = "tnum")
    val label = TextStyle(fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight(500), fontFeatureSettings = "tnum")
    val caption = TextStyle(fontSize = 12.sp, lineHeight = 16.sp, fontWeight = FontWeight(400), fontFeatureSettings = "tnum")
    val tableHeading = TextStyle(fontSize = 13.sp, lineHeight = 18.sp, fontWeight = FontWeight(600), fontFeatureSettings = "tnum")
    val tableData = TextStyle(fontSize = 15.sp, lineHeight = 20.sp, fontWeight = FontWeight(400), fontFeatureSettings = "tnum")
    val numeric = TextStyle(fontSize = 16.sp, lineHeight = 22.sp, fontWeight = FontWeight(500), fontFeatureSettings = "tnum")
}

object VkSpace {
    val s_0 = 0.dp
    val s_1 = 4.dp
    val s_2 = 8.dp
    val s_3 = 12.dp
    val s_4 = 16.dp
    val s_5 = 20.dp
    val s_6 = 24.dp
    val s_8 = 32.dp
    val s_10 = 40.dp
    val s_12 = 48.dp
    val s_16 = 64.dp
}

object VkRadius {
    val xs = 4.dp
    val sm = 6.dp
    val md = 8.dp
    val lg = 12.dp
    val pill = 999.dp
}

object VkSize {
    val sidebar = 240.dp
    val sidebarCollapsed = 64.dp
    val header = 56.dp
    val contentMax = 1600.dp
    val controlDesktop = 36.dp
    val controlMobile = 48.dp
    val touchTargetMin = 44.dp
    val tableRowCompact = 36.dp
    val tableRowComfortable = 44.dp
    val dialogSm = 400.dp
    val dialogMd = 560.dp
    val dialogLg = 800.dp
    val iconSm = 16.dp
    val iconMd = 20.dp
    val iconLg = 24.dp
}

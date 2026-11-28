package `in`.vahikosha.android.ui

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.staticCompositionLocalOf
import com.vahikosha.design.VkColors
import com.vahikosha.design.VkTokens
import com.vahikosha.design.VkType

/** Vahikosha colours for the current theme, from the shared tokens file. */
val LocalVk = staticCompositionLocalOf { VkTokens.Light }

@Composable
fun VkTheme(content: @Composable () -> Unit) {
    val c: VkColors = if (isSystemInDarkTheme()) VkTokens.Dark else VkTokens.Light
    val scheme = (if (isSystemInDarkTheme()) darkColorScheme() else lightColorScheme()).copy(
        primary = c.primary, onPrimary = c.onPrimary, secondary = c.accent,
        background = c.background, onBackground = c.text, surface = c.surface, onSurface = c.text,
        surfaceVariant = c.surfaceSunken, onSurfaceVariant = c.textMuted, outline = c.borderStrong,
        outlineVariant = c.border, error = c.danger, errorContainer = c.dangerSurface,
    )
    val type = Typography(
        headlineMedium = VkType.pageTitle, titleLarge = VkType.sectionTitle, titleMedium = VkType.subsection,
        bodyLarge = VkType.body, bodyMedium = VkType.bodySmall, labelLarge = VkType.label, bodySmall = VkType.caption,
    )
    androidx.compose.runtime.CompositionLocalProvider(LocalVk provides c) {
        MaterialTheme(colorScheme = scheme, typography = type, content = content)
    }
}

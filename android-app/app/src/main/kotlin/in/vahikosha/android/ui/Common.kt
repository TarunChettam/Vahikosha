package `in`.vahikosha.android.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.ui.unit.dp
import com.vahikosha.design.VkRadius
import com.vahikosha.design.VkSize
import com.vahikosha.design.VkSpace

/** Scrollable page with safe insets and keyboard padding, used by every pre-sign-in screen. */
@Composable
fun Page(content: @Composable () -> Unit) {
    val vk = LocalVk.current
    Column(
        Modifier.fillMaxSize().background(vk.background).safeDrawingPadding().imePadding()
            .verticalScroll(rememberScrollState()).padding(VkSpace.s_5),
        verticalArrangement = Arrangement.spacedBy(VkSpace.s_4),
    ) { content() }
}

@Composable
fun Heading(title: String, subtitle: String? = null) {
    Text(title, style = MaterialTheme.typography.headlineMedium, color = LocalVk.current.text)
    if (subtitle != null) Text(subtitle, style = MaterialTheme.typography.bodyLarge, color = LocalVk.current.textMuted)
}

enum class Tone { Info, Success, Warning, Danger }

@Composable
fun Notice(text: String, tone: Tone = Tone.Info, title: String? = null) {
    val vk = LocalVk.current
    val (bg, fg) = when (tone) {
        Tone.Info -> vk.infoSurface to vk.info
        Tone.Success -> vk.successSurface to vk.success
        Tone.Warning -> vk.warningSurface to vk.warning
        Tone.Danger -> vk.dangerSurface to vk.danger
    }
    Column(
        Modifier.fillMaxWidth().background(bg, RoundedCornerShape(VkRadius.md)).border(1.dp, fg, RoundedCornerShape(VkRadius.md))
            .padding(VkSpace.s_3).semantics { liveRegion = LiveRegionMode.Polite },
    ) {
        if (title != null) Text(title, style = MaterialTheme.typography.labelLarge, color = vk.text)
        Text(text, style = MaterialTheme.typography.bodyMedium, color = vk.text)
    }
}

@Composable
fun Field(
    label: String,
    value: String,
    onChange: (String) -> Unit,
    hint: String? = null,
    password: Boolean = false,
    numeric: Boolean = false,
) {
    OutlinedTextField(
        value = value,
        onValueChange = onChange,
        label = { Text(label) },
        supportingText = hint?.let { { Text(it) } },
        singleLine = true,
        visualTransformation = if (password) PasswordVisualTransformation() else VisualTransformation.None,
        keyboardOptions = KeyboardOptions(keyboardType = when { password -> KeyboardType.Password; numeric -> KeyboardType.NumberPassword; else -> KeyboardType.Text }),
        modifier = Modifier.fillMaxWidth().heightIn(min = VkSize.controlMobile),
    )
}

@Composable
fun PrimaryButton(text: String, busy: Boolean, onClick: () -> Unit) {
    Button(onClick = onClick, enabled = !busy, modifier = Modifier.fillMaxWidth().heightIn(min = VkSize.controlMobile), shape = RoundedCornerShape(VkRadius.sm)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(VkSpace.s_2)) {
            if (busy) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = LocalVk.current.onPrimary)
            Text(text)
        }
    }
}

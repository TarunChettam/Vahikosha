package `in`.vahikosha.android

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.compose.runtime.getValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import `in`.vahikosha.android.ui.HomeScreen
import `in`.vahikosha.android.ui.PairScreen
import `in`.vahikosha.android.ui.SignInScreen
import `in`.vahikosha.android.ui.VkTheme
import `in`.vahikosha.android.ui.WaitingScreen

class MainActivity : ComponentActivity() {
    private val vm: AppViewModel by viewModels()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        setContent {
            VkTheme {
                val s by vm.state.collectAsStateWithLifecycle()
                when (val screen = s.screen) {
                    Screen.Pair -> PairScreen(s, vm::pair)
                    Screen.Waiting -> WaitingScreen(s, vm::approvedTrySignIn, vm::forget)
                    Screen.SignIn -> SignInScreen(s, vm::signIn, vm::forget)
                    is Screen.Home -> HomeScreen(s, screen, vm::signOut)
                }
            }
        }
    }
}

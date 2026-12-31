// Written once by `kumi mobile android`; yours from here on.
package {{PACKAGE}}

import android.content.Intent
import android.content.res.Configuration
import android.os.Bundle
import androidx.fragment.app.FragmentActivity

class MainActivity : FragmentActivity(), ShellHost {
    override lateinit var shell: Shell
        private set

    override fun onCreate(savedInstanceState: Bundle?) {
        // The shell builds its screens itself, so nothing is restored from a saved state.
        super.onCreate(null)
        // The tabs and stacks from kumi.toml, around the app's pages (generated/Shell.kt).
        shell = Shell(this)
        shell.start()
        shell.handleDeepLink(intent?.data)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        shell.handleDeepLink(intent.data)
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        shell.applyTheme()
    }

    override fun onDestroy() {
        shell.stop()
        super.onDestroy()
    }
}

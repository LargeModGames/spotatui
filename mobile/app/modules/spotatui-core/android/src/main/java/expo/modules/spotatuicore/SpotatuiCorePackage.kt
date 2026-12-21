package expo.modules.spotatuicore

import android.app.Activity
import android.content.Context
import android.os.Bundle
import expo.modules.core.interfaces.Package
import expo.modules.core.interfaces.ReactActivityLifecycleListener
import kotlin.concurrent.thread

/** Start alongside React Native, only when opening the UI. */
class SpotatuiCorePackage : Package {
  override fun createReactActivityLifecycleListeners(activityContext: Context) =
    listOf(object : ReactActivityLifecycleListener {
      override fun onCreate(activity: Activity, savedInstanceState: Bundle?) {
        val app = activity.applicationContext
        SignInStore.clearAbandoned(app)
        thread(name = "spotatui-start") {
          // The module call reuses the running core or retries on failure.
          runCatching { startCore(app) }
        }
      }
    })
}

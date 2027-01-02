package expo.modules.spotatuicore

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.webkit.WebView
import expo.modules.kotlin.Promise
import expo.modules.kotlin.exception.CodedException
import expo.modules.kotlin.exception.Exceptions
import expo.modules.kotlin.functions.Coroutine
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** The page storage, kept as long as the core: a JavaScript reload must not lose the session token. */
private object SessionStorage {
  val items = ConcurrentHashMap<String, String>()
}

internal fun startCore(context: Context): String {
  SpotatuiMedia.context = context.applicationContext
  SpotatuiNative.setContext(context)
  return SpotatuiNative.start(context.filesDir.absolutePath, context.cacheDir.absolutePath)
}

private const val SIGN_IN_REQUEST = 7301

class SpotatuiCoreModule : Module() {
  private var signIn: Promise? = null

  override fun definition() = ModuleDefinition {
    Name("SpotatuiCore")

    // The start blocks until the core serves, so it leaves the queue all modules share.
    AsyncFunction("start") Coroutine { ->
      val context = appContext.reactContext ?: throw Exceptions.ReactContextLost()
      withContext(Dispatchers.IO) { startCore(context) }
    }

    Function("getItem") { key: String -> SessionStorage.items[key] }

    Function("setItem") { key: String, value: String -> SessionStorage.items[key] = value }

    AsyncFunction("signInToYouTubeMusic") { promise: Promise ->
      if (signIn != null) throw CodedException("the sign-in is already open")
      if (WebView.getCurrentWebViewPackage() == null) throw CodedException("this phone has no web view")
      val activity = appContext.throwingActivity
      signIn = promise
      activity.startActivityForResult(
        Intent(activity, YouTubeMusicSignInActivity::class.java),
        SIGN_IN_REQUEST,
      )
    }

    OnActivityResult { _, (requestCode, resultCode, data) ->
      if (requestCode != SIGN_IN_REQUEST) return@OnActivityResult
      val promise = signIn
      signIn = null
      when (resultCode) {
        Activity.RESULT_OK -> promise?.resolve(true)
        Activity.RESULT_CANCELED -> promise?.resolve(false)
        else -> {
          val error = data?.getStringExtra(YouTubeMusicSignInActivity.ERROR)
          promise?.reject(CodedException(error ?: "the sign-in failed"))
        }
      }
    }
  }
}

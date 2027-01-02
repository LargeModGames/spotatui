package expo.modules.spotatuicore

import android.content.Context
import android.util.Log
import android.webkit.CookieManager
import android.webkit.WebStorage

/**
 * What the sign-in page stores. Android has one web view store for the whole app, on the disk,
 * and nothing else in the app opens a web view.
 */
internal object SignInStore {
  private const val IN_USE = "in_use"

  private fun state(context: Context) =
    context.getSharedPreferences("youtube_music_sign_in", Context.MODE_PRIVATE)

  fun clear(context: Context, then: () -> Unit = {}) {
    WebStorage.getInstance().deleteAllData()
    val cookies = CookieManager.getInstance()
    cookies.removeAllCookies {
      cookies.flush()
      state(context).edit().remove(IN_USE).apply()
      then()
    }
  }

  fun markInUse(context: Context) = state(context).edit().putBoolean(IN_USE, true).apply()

  /** Clears the store of a sign-in whose process ended before its page closed. */
  fun clearAbandoned(context: Context) {
    if (!state(context).contains(IN_USE)) return
    // The app must start on a phone whose web view is gone or gets an update.
    runCatching { clear(context) }.onFailure { Log.w("spotatui", "sign-in store: $it") }
  }
}

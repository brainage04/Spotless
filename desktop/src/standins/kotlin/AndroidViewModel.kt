package androidx.lifecycle

import android.app.Application

abstract class AndroidViewModel(val application: Application) {
    protected open fun onCleared() = Unit
}

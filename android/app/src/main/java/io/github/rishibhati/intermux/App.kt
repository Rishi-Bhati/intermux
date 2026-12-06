package io.github.rishibhati.intermux

import android.app.Application

class App : Application() {
    override fun onCreate() {
        super.onCreate()
        Core.get(this)
    }
}

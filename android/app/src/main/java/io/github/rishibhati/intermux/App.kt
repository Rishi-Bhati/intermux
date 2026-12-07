package io.github.rishibhati.intermux

import android.app.Application

/**
 * Core (engine, network monitor, VPN) is created by the components that need it: the UI, the VPN
 * service, the tile's tap, the boot receiver. Not here: a home-screen widget or the widget icon
 * provider may start this process, and they must not start the engine (they draw the saved copy).
 */
class App : Application()

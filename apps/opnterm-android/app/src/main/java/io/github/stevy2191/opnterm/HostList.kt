// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/**
 * The hosts and their folders, as the lists show them. Read together, so
 * a folder made on another device shows as soon as its hosts do.
 */
class HostList<H, F>(private val readHosts: () -> List<H>, private val readFolders: () -> List<F>) {
    private val _hosts = MutableStateFlow<List<H>>(emptyList())
    val hosts: StateFlow<List<H>> = _hosts.asStateFlow()
    private val _folders = MutableStateFlow<List<F>>(emptyList())
    val folders: StateFlow<List<F>> = _folders.asStateFlow()

    /** Reads both anew. Folders first: a host never shows without its folder. */
    fun reload() {
        _folders.value = readFolders()
        _hosts.value = readHosts()
    }

    fun clear() {
        _hosts.value = emptyList()
        _folders.value = emptyList()
    }
}

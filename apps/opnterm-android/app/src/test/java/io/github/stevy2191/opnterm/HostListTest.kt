// SPDX-License-Identifier: GPL-3.0-or-later
package io.github.stevy2191.opnterm

import org.junit.Assert.assertEquals
import org.junit.Test

class HostListTest {
    @Test
    fun a_reload_brings_the_folders_with_the_hosts() {
        var hosts = listOf<String>()
        var folders = listOf<String>()
        val list = HostList({ hosts }, { folders })
        assertEquals(emptyList<String>(), list.folders.value)
        // A folder and a host in it, made on another device, arrive by sync.
        hosts = listOf("web1")
        folders = listOf("Lab")
        list.reload()
        assertEquals(listOf("web1"), list.hosts.value)
        assertEquals(listOf("Lab"), list.folders.value)
    }

    @Test
    fun locking_clears_both() {
        val list = HostList({ listOf("web1") }, { listOf("Lab") })
        list.reload()
        list.clear()
        assertEquals(emptyList<String>(), list.hosts.value)
        assertEquals(emptyList<String>(), list.folders.value)
    }
}

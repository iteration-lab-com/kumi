// A native screen in place of one page: the example of docs/mobile.md, for examples/invoicing.
// The test of the Android project puts this file where the generated Screens.kt was and builds.
package com.example.invoicing

import android.os.Bundle
import android.view.LayoutInflater
import android.view.View
import android.view.ViewGroup
import android.widget.ArrayAdapter
import android.widget.ListView
import androidx.fragment.app.Fragment
import kumi.client.CustomersListError
import kumi.client.CustomersShowInput
import kumi.client.KumiResult

fun nativeScreen(page: Page, shell: Shell): Fragment? = when (page) {
    is Page.CustomersList -> CustomersFragment()
    else -> null
}

class CustomersFragment : Fragment(), Reloadable, Titled {
    override val title = "Customers"
    private var list: ListView? = null
    private var watching: AutoCloseable? = null

    override fun onCreateView(inflater: LayoutInflater, container: ViewGroup?, savedInstanceState: Bundle?): View {
        val view = ListView(requireContext())
        list = view
        reload()
        return view
    }

    override fun reload() {
        val shell = (activity as? ShellHost)?.shell ?: return
        watching?.close()
        // The client calls back on a thread of its own; views are touched on the main thread.
        watching = shell.client.watchCustomersList { result ->
            list?.post {
                when (result) {
                    is KumiResult.Ok -> {
                        val rows = result.value.customers
                        list?.adapter = ArrayAdapter(requireContext(), android.R.layout.simple_list_item_1, rows.map { it.name })
                        list?.setOnItemClickListener { _, _, at, _ -> shell.open(Page.CustomersShow(CustomersShowInput(id = rows[at].id))) }
                    }
                    is KumiResult.Failed -> if (result.error == CustomersListError.UNAUTHORIZED) shell.signIn()
                }
            }
        }
    }

    override fun onDestroyView() {
        watching?.close()
        list = null
        super.onDestroyView()
    }
}

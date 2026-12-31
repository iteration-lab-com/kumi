// Lists, dates and large numbers through the generated Kotlin client.
//   kotlinc Client.kt Scenario.kt -include-runtime -d scenario.jar && java -jar scenario.jar <the address the server printed>
import kumi.client.KumiClient
import kumi.client.KumiResult
import kumi.client.ThingsAddError
import kumi.client.ThingsAddInput
import kumi.client.ThingsListInput
import kotlin.system.exitProcess

fun check(what: String, ok: Boolean, got: Any? = null) {
    if (!ok) {
        println("FAILED: $what" + (if (got == null) "" else " · got $got"))
        exitProcess(1)
    }
    println("ok: $what")
}

fun main(args: Array<String>) {
    val client = KumiClient(args.firstOrNull() ?: error("usage: java -jar scenario.jar <the address the server printed, as http://host:port>"))

    // The types are the spec's: a list of texts, a date as text, an optional time, a 64-bit number.
    val added = client.thingsAdd(ThingsAddInput(name = "first", day = "2027-01-02", tags = listOf("x", "it's \"y\""), big = 5))
    check("an action takes a list and a date", added is KumiResult.Ok && added.value.id == 1L, added)
    if (added !is KumiResult.Ok) return
    val tags: List<String> = added.value.tags
    check("a list comes back as a list", tags == listOf("x", "it's \"y\""), tags)
    check("a date comes back as its text", added.value.day == "2027-01-02" && added.value.at == null, added.value)

    val second = client.thingsAdd(ThingsAddInput(name = "second", day = "2027-01-03", at = "2027-01-03T10:00:00+02:00", big = Long.MAX_VALUE))
    check("a time is kept in UTC, and an int is 64 bits", second is KumiResult.Ok && second.value.at == "2027-01-03T08:00:00.000Z" && second.value.big == Long.MAX_VALUE && second.value.tags.isEmpty(), second)

    val listed = client.thingsList(ThingsListInput(ids = listOf(1, 2, 99), since = "2027-01-01"))
    check("a page takes a list in its query string", listed is KumiResult.Ok && listed.value.things.size == 2, listed)
    if (listed !is KumiResult.Ok) return
    val ids: List<Long> = listed.value.ids
    check("a list of numbers comes back", ids == listOf(1L, 2L) && listed.value.things[0].day == "2027-01-02", listed.value)
    val none = client.thingsList(ThingsListInput())
    check("an empty list is sent as nothing", none is KumiResult.Ok && none.value.things.isEmpty(), none)

    val bad = client.thingsAdd(ThingsAddInput(name = "third", day = "2027-13-01", big = 1))
    check("a date that is not one is invalid", bad is KumiResult.Failed && bad.error == ThingsAddError.INVALID && (bad.failure.detail ?: "").startsWith("day: must be a date"), bad)

    // The seed holds a row whose number no double holds exactly: 2^53 + 1.
    val huge = client.thingsList(ThingsListInput(ids = listOf(1000)))
    check("a number beyond 2^53 is read exactly", huge is KumiResult.Ok && huge.value.things.firstOrNull()?.big == 9007199254740993L, huge)

    println("kotlin client: all steps passed")
    exitProcess(0)
}

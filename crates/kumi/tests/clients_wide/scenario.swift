// Lists, dates and large numbers through the generated Swift client.
//   ./scenario <the address the server printed>
import Foundation

func check(_ what: String, _ ok: Bool, _ got: Any? = nil) {
    if !ok {
        print("FAILED: \(what)" + (got.map { " · got \($0)" } ?? ""))
        exit(1)
    }
    print("ok: \(what)")
}

@main
struct Scenario {
    static func main() async {
        guard CommandLine.arguments.count > 1 else { fatalError("usage: scenario <the address the server printed, as http://host:port>") }
        let url = CommandLine.arguments[1]
        let client = KumiClient(baseURL: url)
        do {
            let added = try await client.thingsAdd(ThingsAddInput(name: "first", day: "2027-01-02", at: nil, tags: ["x", "it's \"y\""], big: 5))
            let tags: [String] = added.tags
            check("an action takes a list and a date", added.id == 1 && tags == ["x", "it's \"y\""] && added.day == "2027-01-02" && added.at == nil, added)
            let second = try await client.thingsAdd(ThingsAddInput(name: "second", day: "2027-01-03", at: "2027-01-03T10:00:00+02:00", tags: [], big: Int.max))
            check("a time is kept in UTC, and an int is 64 bits", second.at == "2027-01-03T08:00:00.000Z" && second.big == Int.max, second)
            let listed = try await client.thingsList(ThingsListInput(ids: [1, 2, 99], since: "2027-01-01"))
            let ids: [Int] = listed.ids
            check("a page takes a list in its query string", listed.things.count == 2 && ids == [1, 2] && listed.things[0].day == "2027-01-02", listed)
            let none = try await client.thingsList(ThingsListInput(ids: [], since: nil))
            check("an empty list is sent as nothing", none.things.isEmpty, none)
            let huge = try await client.thingsList(ThingsListInput(ids: [1000], since: nil))
            check("a number beyond 2^53 is read exactly", huge.things.first?.big == 9007199254740993, huge)
        } catch {
            check("no call fails", false, error)
        }
        do {
            _ = try await client.thingsAdd(ThingsAddInput(name: "third", day: "2027-13-01", at: nil, tags: [], big: 1))
            check("a date that is not one is invalid", false)
        } catch {
            // The error is the script's own type: the switch names its case.
            switch error {
            case .invalid(let failure): check("a date that is not one is invalid", (failure.detail ?? "").hasPrefix("day: must be a date"), failure)
            default: check("a date that is not one is invalid", false, error)
            }
        }
        print("swift client: all steps passed")
    }
}

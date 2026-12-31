import { Job } from "@boringnode/queue";
import { db } from "@/lib/db";
import { mailer } from "@/lib/mail";

/** Send the welcome mail of a new account, then note that it was sent. */
export default class WelcomeJob extends Job<{ accountId: number }> {
  static options = { name: "WelcomeJob" };

  async execute() {
    const account = await db()("accounts").where({ id: this.payload.accountId }).first("id", "email", "name");
    if (!account) return;
    await mailer().sendMail({
      from: "welcome@example.com",
      to: account.email,
      subject: `Welcome, ${account.name}`,
      headers: { "X-Account": String(account.id) },
      text: `Hello ${account.name}, your account ${account.id} is ready.`,
    });
    await db()("accounts").where({ id: account.id }).update({ welcomed: 1 });
  }
}

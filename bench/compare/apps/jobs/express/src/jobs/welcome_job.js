import { Job } from "@boringnode/queue";

/** Send the welcome mail of a new account, then note that it was sent. */
export default class WelcomeJob extends Job {
  static options = { name: "WelcomeJob" };

  constructor({ db, mailer }) {
    super();
    this.db = db;
    this.mailer = mailer;
  }

  async execute() {
    const account = await this.db("accounts").where({ id: this.payload.accountId }).first("id", "email", "name");
    if (!account) return;
    await this.mailer.sendMail({
      from: "welcome@example.com",
      to: account.email,
      subject: `Welcome, ${account.name}`,
      headers: { "X-Account": String(account.id) },
      text: `Hello ${account.name}, your account ${account.id} is ready.`,
    });
    await this.db("accounts").where({ id: account.id }).update({ welcomed: 1 });
  }
}

# Email & notifications — checks

Do these with [101's checks](101-account-changes-in-app-checks.md): the server started with mail
and Mailpit open at http://localhost:8025.

- [ ] After the password change, Mailpit shows "Your password was changed" to the account's address, naming your username
- [ ] After the email change, Mailpit shows "Your email address was changed" to the **old** address, naming the new one; the new address gets only the code
- [ ] With the app's language set to Deutsch, the next notice comes in German
- [ ] The server's log has no "notice failed" line

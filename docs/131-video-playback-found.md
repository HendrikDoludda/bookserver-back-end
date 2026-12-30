# Found while building 131

- `bookserver-front-end/test/ui/reports/report_screens_test.dart:400` · "renames and deletes a report" waits a fixed pause for the dialog to close, not for the dialog itself · on a very busy computer, such as a CI runner, it can fail although the app is right

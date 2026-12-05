# Folder picker for uploads

State: in progress

The upload screen's folder ([05](05-uploads-and-ingestion.md)) can be typed or browsed: Browse
lists the folders inside the chosen directory level by level, so a file lands beside its series'
other files.

## Build
- [x] 1.5 h · `GET /directories/{id}/folders?path=…` (`AdminSession`): the sub-folders at that path — visible, real folders with UTF-8 names — in natural order; 404 for a missing path, 400 for `..`; `ARCHITECTURE.md`: it and an upload's answer join the admin answers that may carry a path inside a directory [BE]
- [x] 1 h · Browse in the upload screen: the directory's folders level by level, from the part of the typed folder that exists, with Up; the chosen one filling the folder [FE]
- [ ] 0.5 h · Check by hand: Browse finds a series' folder three levels down, and a file uploaded there joins that series

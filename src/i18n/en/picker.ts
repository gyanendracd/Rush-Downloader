/* English text of the folder picker (src/FolderPicker.tsx). */
import { plural } from "../format";

export const picker = {
  title: "Choose a folder",
  titleMany: "Choose folders",
  /** The user's own folders, down the side; drives go by their own names. */
  placesLabel: "Places",
  places: {
    home: "Home",
    desktop: "Desktop",
    documents: "Documents",
    downloads: "Downloads",
    pictures: "Pictures",
    videos: "Videos",
    music: "Music",
  },
  up: "Up one folder",
  wayLabel: "The way to this folder",
  foldersLabel: (name: string) => `Folders in ${name}`,
  open: (name: string) => `Open ${name}`,
  empty: "There are no folders in here.",
  /** Said beside the buttons, so a folder that shows no folders is not taken for an empty one. */
  files: (n: number) => plural(n, { one: "# file in this folder", other: "# files in this folder" }),
  pathLabel: "Path of the folder",
  pathHint: "Type or paste a path, then press Enter",
  newFolder: "New folder",
  newName: "Name of the new folder",
  create: "Create",
  cancel: "Cancel",
  /** The main button: the folder marked, or the one that is open. */
  choose: (name: string) => `Choose ${name}`,
  chooseMany: (n: number) => plural(n, { one: "Choose # folder", other: "Choose # folders" }),
};

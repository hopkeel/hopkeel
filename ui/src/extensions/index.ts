import { DOCKER } from "./docker";
import { HOST_STATS } from "./hoststats";
import { defineExtension } from "./registry";

/** Every built-in extension, registered once at app start. */
defineExtension(HOST_STATS);
defineExtension(DOCKER);

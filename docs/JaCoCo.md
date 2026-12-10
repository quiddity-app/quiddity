type:: tool

- Java and Kotlin code coverage, whose XML report SonarCloud reads. https://www.jacoco.org/
- The Kotlin plugins' Gradle tests write the report in the `android` job, which uploads it, and the `sonarcloud` job hands it to [[SonarCloud]] as `sonar.coverage.jacoco.xmlReportPaths`. Each plugin is a module, so each module is given both reports and imports the one that owns its files.
